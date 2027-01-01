use eframe::egui::{Context, Id};

// A second launch or an explicit Show can arrive while startup is still
// waiting for the tray host. That request takes precedence over auto-hide.
fn request_show(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(Id::new("tray-show-requested"), ()));
}

pub(crate) fn show_requested(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<()>(Id::new("tray-show-requested")).is_some())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HideReason {
    Startup,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Open,
    StopAppMic,
    Stored(crate::model::Slot),
    Local { name: String, revision: [u8; 32] },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub device: String,
    pub pid: u16,
    // Only numbered workspaces have a unit. Every device item, including
    // one in the primary editor, must still pin its physical transport.
    pub unit: Option<crate::catalog::units::Unit>,
    pub arrival: Option<crate::catalog::units::Unit>,
    pub child: Option<(u16, crate::pairing::Inventory)>,
    pub generation: u64,
    pub connection: u16,
    pub title: String,
    pub action: Action,
    pub checked: bool,
}

impl Item {
    // Battery text and checkmarks can change while the menu is open.
    // A stored slot's alias is part of the choice, even in a new language.
    pub fn same_choice(&self, other: &Self) -> bool {
        self.same_device(other)
            && self.action == other.action
            && (!matches!(self.action, Action::Stored(_)) || self.title == other.title)
    }

    pub fn same_device(&self, other: &Self) -> bool {
        self.action != Action::StopAppMic
            && other.action != Action::StopAppMic
            && self.arrival.is_some()
            && (self.unit, self.pid, self.connection) == (other.unit, other.pid, other.connection)
            && self.arrival == other.arrival
            && self.child == other.child
            && self.generation == other.generation
    }
}

// Navigation can keep only the latest choice. A request to stop the
// microphone must survive any subsequent choices until the next logic tick.
#[derive(Default)]
struct Selection {
    item: Option<Item>,
    stop_mic: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureRequest {
    StopAppMic,
    Quit,
}

impl Selection {
    // Consume Stop only. Quit still has to pass through the normal exit
    // flow after any in-progress device handoff or lighting restoration.
    fn capture_request(&mut self, quit: bool) -> Option<CaptureRequest> {
        let stop = std::mem::take(&mut self.stop_mic);
        if quit {
            Some(CaptureRequest::Quit)
        } else {
            stop.then_some(CaptureRequest::StopAppMic)
        }
    }

    fn choose(&mut self, item: Item) {
        if item.action == Action::StopAppMic {
            self.stop_mic = true;
        } else {
            self.item = Some(item);
        }
    }
}

#[cfg(windows)]
mod presentation;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{ACTIVATE, Tray};
#[cfg(unix)]
mod desktop;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
pub(crate) use desktop::{Tray, WindowMode};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use wayland::wait_for_show;
#[cfg(target_os = "linux")]
pub(crate) use wayland::{releasing_window, run_native};

#[cfg(not(target_os = "linux"))]
pub(crate) fn run_native(
    name: &str,
    options: eframe::NativeOptions,
    create: impl FnOnce(&eframe::CreationContext<'_>) -> anyhow::Result<crate::ui::Window>,
) -> eframe::Result {
    let create: eframe::AppCreator<'_> = Box::new(move |cc| Ok(Box::new(create(cc)?)));
    #[cfg(windows)]
    if options.renderer == eframe::Renderer::Wgpu {
        return presentation::run(name, options, create);
    }
    #[cfg(windows)]
    let options = scene_input(options);
    eframe::run_native(name, options, create)
}

// NativeOptions drops its event loop callback when cloned. Install it on
// the final options for either renderer, including the DX12 fallback.
#[cfg(windows)]
fn scene_input(mut options: eframe::NativeOptions) -> eframe::NativeOptions {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let original = options.event_loop_builder.take();
    options.event_loop_builder = Some(Box::new(move |builder| {
        if let Some(setup) = original {
            setup(builder);
        }
        builder.with_msg_hook(|message| {
            // SAFETY: winit lends a pointer to the current MSG for this
            // callback only. Do not consume the message or retain its data.
            let msg =
                unsafe { &*message.cast::<windows_sys::Win32::UI::WindowsAndMessaging::MSG>() };
            crate::catalog::scenes::refresh_lock_indicators(msg.message);
            crate::studio::trigger::foreground_message(msg.message, msg.wParam, msg.lParam);
            false
        });
    }));
    options
}
