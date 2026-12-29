use super::*;

fn bus() -> Shared {
    let mut bus = Shared::new(Default::default());
    bus.meters = Some(Default::default());
    bus
}

fn render(
    bus: &Shared,
    busy: bool,
    frames: u32,
    data: &mut [f32; 8],
    play: impl FnMut(&mut [f32]) + Send + 'static,
) -> (i32, bool) {
    let state = Box::pin(Callback {
        shared: bus.clone(),
        limit: 4,
        busy: AtomicBool::new(busy),
        work: UnsafeCell::new(Work::Play(Box::new(play))),
        _pin: PhantomPinned,
    });
    let mut list = audio::AudioBufferList {
        mNumberBuffers: 1,
        mBuffers: [audio::AudioBuffer {
            mNumberChannels: 2,
            mDataByteSize: size_of_val(data) as u32,
            mData: data.as_mut_ptr().cast(),
        }],
    };
    let mut flags = au::AudioUnitRenderActionFlags::empty();
    // SAFETY: an AudioTimeStamp with no validity flags is all scalars.
    // This pure playback callback never asks HAL to render any input.
    let mut time: audio::AudioTimeStamp = unsafe { std::mem::zeroed() };
    // SAFETY: the callback and complete output allocation outlive the call.
    let status = unsafe {
        dispatch(
            NonNull::from(state.as_ref().get_ref()).cast(),
            NonNull::from(&mut flags),
            NonNull::from(&mut time),
            0,
            frames,
            &mut list,
        )
    };
    (
        status,
        flags.contains(au::AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence),
    )
}

#[test]
fn valid_output_heartbeats_while_closed_and_silences_a_concurrent_stop() {
    let bus = bus();
    let beat = &bus.meters.as_ref().unwrap().rendering;
    let mut data = [1.; 8];
    assert_eq!(
        render(&bus, false, 4, &mut data, |s| s.fill(0.5)),
        (0, true)
    );
    assert_eq!(data, [0.; 8]);
    assert!(beat.swap(false, Ordering::AcqRel));
    bus.opened.store(true, Ordering::Release);
    assert_eq!(
        render(&bus, false, 4, &mut data, |s| s.fill(0.5)),
        (0, false)
    );
    assert_eq!(data, [0.5; 8]);
    assert!(beat.swap(false, Ordering::AcqRel));
    let stop = bus.clone();
    assert_eq!(
        render(&bus, false, 4, &mut data, move |s| {
            s.fill(0.5);
            stop.stop()
        }),
        (0, true)
    );
    assert_eq!(data, [0.; 8]);
    assert!(beat.load(Ordering::Acquire));
    assert!(!bus.failed.load(Ordering::Acquire));
}

#[test]
fn reentrant_or_invalid_callbacks_stop_without_entering_the_renderer() {
    for (busy, frames) in [(true, 4), (false, 0), (false, 3), (false, 5)] {
        let bus = bus();
        let entered = std::sync::Arc::new(AtomicBool::new(false));
        let check = entered.clone();
        let (status, silent) = render(&bus, busy, frames, &mut [1.; 8], move |_| {
            check.store(true, Ordering::Release)
        });
        assert_ne!(status, 0);
        assert!(silent && bus.failed.load(Ordering::Acquire));
        assert!(!entered.load(Ordering::Acquire));
        assert!(
            !bus.meters
                .as_ref()
                .unwrap()
                .rendering
                .load(Ordering::Acquire)
        );
    }
}
