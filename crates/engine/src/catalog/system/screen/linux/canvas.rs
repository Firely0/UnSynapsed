//! Pixel coordinates in a file require the desktop mode, not permission
//! to sample the focused window or the pointer. Core Wayland has no primary
//! output. Decline ambiguous layouts instead of guessing a monitor.
use crate::wayland::{self, Queue};
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{
        wl_callback,
        wl_output::{self, Mode},
        wl_registry,
    },
};

/// The physical pixel canvas for a Synapse import or export on Wayland.
pub fn wayland_canvas() -> Option<[i32; 2]> {
    let session = &*crate::foreground::LINUX_SESSION;
    if crate::TEST_SUPPORT || !session.wayland || session.inherited_socket {
        return None;
    }
    // Profile packages can contain many individual XML files. Share a
    // short-lived answer (including a timeout) on the importing thread.
    type Sample = (Instant, Option<[i32; 2]>);
    thread_local! {
        static CACHE: std::cell::Cell<Option<Sample>> = const { std::cell::Cell::new(None) };
    }
    if let Some((at, pixels)) = CACHE.get()
        && at.elapsed() < Duration::from_millis(250)
    {
        return pixels;
    }
    let run = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?
            .block_on(async {
                tokio::time::timeout(Duration::from_millis(250), read())
                    .await
                    .ok()?
            })
    };
    let pixels = if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::Builder::new().spawn(run).ok()?.join().ok()?
    } else {
        run()
    };
    CACHE.set(Some((Instant::now(), pixels)));
    pixels
}

async fn read() -> Option<[i32; 2]> {
    let (socket, _) = wayland::connect(&wayland::display()?).await.ok()?;
    let mut q = Queue::open(socket, Canvas::default()).ok()?;
    q.bus.display().sync(&q.handle(), ());
    // The sync barrier covers registry enumeration. The selected output
    // replies to a later bind with its own Done event.
    while !q.state.invalid && (!q.state.listed || (q.state.name.is_some() && !q.state.done)) {
        q.dispatch().await.ok()?;
    }
    q.state.pixels()
}

#[derive(Default)]
struct Canvas {
    listed: bool,
    name: Option<u32>,
    invalid: bool,
    done: bool,
    swapped: Option<bool>,
    mode: Option<[i32; 2]>,
}

impl Canvas {
    fn pixels(&self) -> Option<[i32; 2]> {
        if self.invalid || !self.listed || !self.done {
            return None;
        }
        let [w, h] = self.mode?;
        if !(1..=131072).contains(&w) || !(1..=131072).contains(&h) {
            return None;
        }
        Some(if self.swapped? { [h, w] } else { [w, h] })
    }
    fn output(&mut self, event: wl_output::Event) {
        match event {
            wl_output::Event::Geometry { transform, .. } => {
                self.done = false;
                self.swapped = match transform {
                    WEnum::Value(t) => Some(u32::from(t) & 1 != 0),
                    _ => None,
                };
            }
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(Mode::Current) => {
                self.done = false;
                let mode = [width, height];
                self.invalid |= self.mode.replace(mode).is_some_and(|old| old != mode);
            }
            wl_output::Event::Done => self.done = true,
            _ => (),
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Canvas {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_output" => {
                if s.name.is_some() || version < 2 {
                    s.invalid = true;
                    return;
                }
                s.name = Some(name);
                r.bind::<wl_output::WlOutput, _, _>(name, 2, q, ());
            }
            wl_registry::Event::GlobalRemove { name } if s.name == Some(name) => s.invalid = true,
            _ => (),
        }
    }
}
impl Dispatch<wl_callback::WlCallback, ()> for Canvas {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.listed = true;
    }
}
impl Dispatch<wl_output::WlOutput, ()> for Canvas {
    fn event(
        s: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.output(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_complete_and_stable_current_mode_can_define_the_canvas() {
        let mut d = Canvas::default();
        let mode = |flags, width| wl_output::Event::Mode {
            flags: WEnum::Value(flags),
            width,
            height: 1440,
            refresh: 60000,
        };
        d.output(mode(Mode::Preferred, 1920));
        d.output(wl_output::Event::Done);
        assert_eq!(d.pixels(), None);
        d.listed = true;
        d.output(mode(Mode::Current, 2560));
        d.output(wl_output::Event::Done);
        assert_eq!(d.pixels(), None);
        d.output(wl_output::Event::Geometry {
            x: 0,
            y: 0,
            physical_width: 0,
            physical_height: 0,
            subpixel: WEnum::Unknown(0),
            make: String::new(),
            model: String::new(),
            transform: WEnum::Value(wl_output::Transform::Flipped90),
        });
        assert_eq!(d.pixels(), None);
        d.output(wl_output::Event::Done);
        assert_eq!(d.pixels(), Some([1440, 2560]));
        d.output(mode(Mode::Current, 1920));
        d.output(wl_output::Event::Done);
        assert_eq!(d.pixels(), None);
    }
}
