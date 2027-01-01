//! One callback and one stable allocation for the lifetime of an AUHAL
//! unit. No hardware configuration or callback-time buffer resizing.
//! <https://developer.apple.com/library/archive/technotes/tn2091/_index.html>
//! <https://developer.apple.com/documentation/audiotoolbox/kaudiounitproperty_maximumframesperslice>
use super::{AudioUnit, Element, Scope, Shared, audio};
use anyhow::{Context, Result, ensure};
use objc2_audio_toolbox as au;
use std::{
    cell::UnsafeCell,
    ffi::c_void,
    marker::PhantomPinned,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    ptr::{self, NonNull},
    sync::atomic::{AtomicBool, Ordering},
};

mod buffer;
pub(super) const MAX_FRAMES: u32 = buffer::MAX_FRAMES;

const FORMAT: &str = "Playback format changed. Reselect the device.";
type Receive = Box<dyn FnMut(&[f32]) -> bool + Send>;
type Render = Box<dyn FnMut(&mut [f32]) + Send>;

enum Work {
    Listen {
        instance: au::AudioUnit,
        input: buffer::Input,
        receive: Receive,
    },
    Play(Render),
}

struct Callback {
    shared: Shared,
    limit: u32,
    busy: AtomicBool,
    work: UnsafeCell<Work>,
    _pin: PhantomPinned,
}

// Fields drop in order. AudioUnit stops, uninitializes and disposes its
// instance before releasing the refcon, including on setup/start errors.
// Never install a second callback through the coreaudio-rs helpers.
pub(super) struct Unit {
    unit: AudioUnit,
    callback: Pin<Box<Callback>>,
}

impl Unit {
    pub(super) fn input(
        unit: AudioUnit,
        shared: &Shared,
        channels: usize,
        receive: impl FnMut(&[f32]) -> bool + Send + 'static,
    ) -> Result<Self> {
        let limit = maximum(&unit)?;
        let input = buffer::Input::new(limit, channels).context(FORMAT)?;
        let instance = *unit.as_ref();
        Self::bind(
            unit,
            shared,
            limit,
            Work::Listen {
                instance,
                input,
                receive: Box::new(receive),
            },
        )
    }

    pub(super) fn output(
        unit: AudioUnit,
        shared: &Shared,
        render: impl FnMut(&mut [f32]) + Send + 'static,
    ) -> Result<Self> {
        let limit = maximum(&unit)?;
        Self::bind(unit, shared, limit, Work::Play(Box::new(render)))
    }

    fn bind(unit: AudioUnit, shared: &Shared, limit: u32, work: Work) -> Result<Self> {
        let (property, scope) = match work {
            Work::Listen { .. } => (au::kAudioOutputUnitProperty_SetInputCallback, Scope::Global),
            Work::Play(_) => (au::kAudioUnitProperty_SetRenderCallback, Scope::Input),
        };
        let callback = Box::pin(Callback {
            shared: shared.clone(),
            limit,
            busy: AtomicBool::new(false),
            work: UnsafeCell::new(work),
            _pin: PhantomPinned,
        });
        let handler = au::AURenderCallbackStruct {
            inputProc: Some(dispatch),
            inputProcRefCon: ptr::from_ref(callback.as_ref().get_ref()).cast_mut().cast(),
        };
        let mut bound = Self { unit, callback };
        bound
            .unit
            .set_property(property, scope, Element::Output, Some(&handler))?;
        Ok(bound)
    }

    pub(super) fn initialize(&mut self) -> Result<()> {
        self.unit.initialize()?;
        // Some I/O units revise this after allocating their resources.
        ensure!(maximum(&self.unit)? <= self.callback.limit, FORMAT);
        Ok(())
    }

    pub(super) fn start(&mut self) -> Result<()> {
        self.unit.start()?;
        Ok(())
    }

    pub(super) fn unit(&self) -> &AudioUnit {
        &self.unit
    }
}

fn maximum(unit: &AudioUnit) -> Result<u32> {
    let limit = unit.get_property(
        au::kAudioUnitProperty_MaximumFramesPerSlice,
        Scope::Global,
        Element::Output,
    )?;
    ensure!((1..=MAX_FRAMES).contains(&limit), FORMAT);
    Ok(limit)
}

unsafe extern "C-unwind" fn dispatch(
    context: NonNull<c_void>,
    mut flags: NonNull<au::AudioUnitRenderActionFlags>,
    stamp: NonNull<audio::AudioTimeStamp>,
    bus: u32,
    frames: u32,
    list: *mut audio::AudioBufferList,
) -> i32 {
    // SAFETY: bind registers this exact pinned refcon for the lifetime
    // of the unit. Only the atomic owner may access the mutable work.
    let state = unsafe { context.cast::<Callback>().as_ref() };
    let silence = au::AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence;
    let success = if frames == 0 || frames > state.limit || state.busy.swap(true, Ordering::Acquire)
    {
        false
    } else {
        let result = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the acquire/release guard excludes overlapping
            // invocations. The worker never dereferences this cell.
            match unsafe { &mut *state.work.get() } {
                Work::Listen {
                    instance,
                    input,
                    receive,
                } if bus == 1 => {
                    let data = input.render(frames, |buffers| {
                        // SAFETY: AUHAL supplied the flags and timestamp for
                        // this invocation. One bounded, writable interleaved
                        // buffer belongs to this unit for the entire render.
                        unsafe {
                            au::AudioUnitRender(
                                *instance,
                                flags.as_ptr(),
                                stamp,
                                bus,
                                frames,
                                NonNull::from(buffers),
                            ) == 0
                        }
                    });
                    data.is_some_and(|data| {
                        // SAFETY: AUHAL owns the flags for this invocation.
                        // Silent slices cannot authorize a tap redirect.
                        if unsafe { flags.as_ref().contains(silence) } {
                            data.fill(0.);
                        }
                        state.shared.stopped() || receive(data)
                    })
                }
                Work::Play(render) if bus == 0 => {
                    // SAFETY: the playback unit supplies its own exclusive
                    // output buffer. Check layout before touching any data.
                    unsafe {
                        buffer::output(list, frames, |data| {
                            render(data);
                            // Stop or a gate change can race the DSP block.
                            if state.shared.stopped()
                                || !state.shared.opened.load(Ordering::Acquire)
                            {
                                data.fill(0.);
                                flags.as_mut().insert(silence);
                            }
                            if let Some(meters) = &state.shared.meters {
                                meters.rendering.store(true, Ordering::Release);
                            }
                        })
                    }
                }
                _ => false,
            }
        }));
        state.busy.store(false, Ordering::Release);
        result.unwrap_or(false)
    };
    if success {
        0
    } else {
        state.shared.fail();
        // SAFETY: flags are writable for this invocation only.
        unsafe { flags.as_mut().insert(silence) };
        au::kAudioUnitErr_CannotDoInCurrentContext
    }
}

#[cfg(test)]
mod tests;
