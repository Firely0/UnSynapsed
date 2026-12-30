#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Open,
    StopAppMic,
    Stored(crate::model::Slot),
    Local(String),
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
    eframe::run_native(name, options, create)
}
