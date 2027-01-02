//! Frozen support reports. Read only the compiled catalog and results already
//! in this editor. Keep the clipboard format independent of UI language.
//! In particular, never render error strings or debug-print a worker result.
use super::*;
use crate::build_label;
use crate::catalog::{PRODUCTS, units::Unit};
use navigation::Workspace;
mod operation;
pub(super) use operation::Audio;
use operation::{Completed, Request};
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct State {
    before_sleep: Option<(operation::Scope, unsynapsed_engine::lighting::SleepCheck)>,
    pending: Option<Request>,
    last: Option<Completed>,
    preview: Option<Preview>,
}

// A dock's physical ID can also be the logical route of a paired mouse.
// Never expose the mouse's slot, readings or last operation on the dock page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Device {
    Mouse(u16),
    Catalog(u16),
}

impl Device {
    fn pid(self) -> u16 {
        match self {
            Self::Mouse(id) | Self::Catalog(id) => id,
        }
    }
    fn product(self) -> u16 {
        match self {
            Self::Mouse(id) => route(id).paired().unwrap_or(route(id).pid),
            Self::Catalog(pid) => pid,
        }
    }
    fn transport(self) -> u16 {
        match self {
            Self::Mouse(id) => route(id).pid,
            Self::Catalog(pid) => pid,
        }
    }
}

impl App {
    fn catalog_device(&self, pid: u16) -> Device {
        if Screen::dedicated(pid) == Some(Screen::Customize) {
            // Mirror the single synthetic cable card in Devices & Modules.
            Device::Mouse(self.hardware.dock_route(pid).map_or(pid, |r| r.id))
        } else {
            Device::Catalog(pid)
        }
    }

    fn report_device(&self, pid: Option<u16>) -> Option<Device> {
        if let Some(pid) = pid {
            return Some(self.catalog_device(pid));
        }
        // A tray selection or delayed save may have opened the review
        // over a different page. Report the device named by the failure.
        if self.switch_report_prompt() {
            return self.report.last.as_ref().map(|r| r.request.device);
        }
        match self.mouse_review() {
            Some(Target::Mouse) => return Some(Device::Mouse(self.pid)),
            Some(Target::Dock) => return Some(Device::Catalog(DOCK)),
            _ => {}
        }
        let selected = self.hardware.selected.map(|pid| self.catalog_device(pid));
        match self.page.group() {
            Workspace::Dock => Some(Device::Catalog(DOCK)),
            Workspace::Product | Workspace::Dashboard | Workspace::Studio => selected,
            Workspace::Mouse if self.online => Some(Device::Mouse(self.pid)),
            _ => {
                // Opening can fail before the editor ever receives a snapshot.
                // The startup default is a library choice, not a detected dock.
                // A failed attempt in General can leave another editor online.
                let last = self.report.last.as_ref().map(|r| r.request.device);
                if let Some(device @ Device::Mouse(_)) = last
                    && self.current_report(device).is_some()
                {
                    return Some(device);
                }
                if self.online {
                    return Some(Device::Mouse(self.pid));
                }
                if self.page.group() == Workspace::Mouse {
                    return selected.filter(|s| matches!(s, Device::Mouse(_)));
                }
                selected
            }
        }
    }

    /// Use a resolved endpoint only. A receiver child has the physical
    /// arrival of its master. Numbered siblings each have a separate editor.
    fn report_unit(&self, device: Device) -> Option<Unit> {
        let pid = device.transport();
        let unique = |id| self.hardware.connected.iter().filter(|&&p| p == id).count() == 1;
        if !self.hardware.inventory_current || !self.inventory_available() || !unique(pid) {
            return None;
        }
        if let Device::Mouse(id) = device
            && route(id).paired().is_some()
            && !self.hardware.paired_routes.contains(&id)
        {
            return None;
        }
        let master = self.hardware.radios.get(&pid).copied().unwrap_or(pid);
        if master != pid && (!unique(master) || !crate::pairing::carries(master, pid)) {
            return None;
        }
        let unit = self.hardware.arrival(pid)?;
        if unit.pid != master
            || unit.bluetooth != PRODUCTS.get(&master).is_some_and(|p| p.bluetooth)
            || !unit.bluetooth && unit == unit.persistent()
            || self.devices.current.is_some_and(|(u, _)| u != unit)
        {
            return None;
        }
        #[cfg(target_os = "linux")]
        if pid == crate::catalog::display::FAST && self.hardware.separate_raptors() {
            return None;
        }
        Some(unit)
    }

    fn report_slot(&self, device: Device) -> Option<u8> {
        match device {
            Device::Mouse(id) => (self.online && self.pid == id).then_some(self.snap.slot),
            Device::Catalog(DOCK) => None,
            Device::Catalog(pid) => self.active_catalog_slot(pid),
        }
        .filter(|&id| id != 0)
    }

    fn current_report(&self, device: Device) -> Option<&Completed> {
        self.report
            .last
            .as_ref()
            .filter(|r| r.request.device == device && r.request.current(self))
    }

    // Current worker rules and a previous suspend are separate observations.
    fn dock_sleep_lines(&self) -> [String; 3] {
        let active = |target, enabled: fn(&LightOptions) -> bool| {
            if self.snap.rules.get(&target).is_some_and(enabled) {
                "on"
            } else {
                "off"
            }
        };
        let rules = format!(
            "Sleep rules now = mouse {}, dock {}",
            active(Target::Mouse, |r| r.sleep_off),
            active(Target::Dock, |r| r.sleep_off)
        );
        let display = format!(
            "Display rules now = mouse {}, dock {}",
            active(Target::Mouse, |r| r.display),
            active(Target::Dock, |r| r.display)
        );
        let Some(check) = self.dock_sleep_report() else {
            return [
                rules,
                display,
                "Suspend check = no verified reading for this connection and profile".into(),
            ];
        };
        let levels = match check.zero_levels {
            Some(1) => "1 zone at zero brightness".into(),
            Some(n) => format!("{n} zones at zero brightness"),
            None => "final brightness unconfirmed".into(),
        };
        let reading = format!(
            "Mouse before suspend = {}, {levels}, effects checked {}, attempted {}, confirmed off {}",
            if check.charging {
                "docked or charging"
            } else {
                "charging unconfirmed"
            },
            check.checked,
            check.attempted,
            check.confirmed
        );
        [rules, display, reading]
    }

    #[cfg(test)]
    pub(in crate::ui) fn catalog_report_text(&self, pid: u16) -> String {
        self.report_lines(Some(self.catalog_device(pid))).join("\n")
    }
    fn report_lines(&self, device: Option<Device>) -> Vec<String> {
        let inventory = if self.stopped {
            "worker stopped"
        } else if self.hardware.inventory_failed() {
            "failed"
        } else if !self.hardware.inventory_current || !self.inventory_available() {
            "unknown"
        } else if self.hardware.connected.is_empty() && self.hardware.units.is_empty() {
            "no devices"
        } else {
            "completed"
        };
        let mut lines = vec![
            build_label(option_env!("UNSYNAPSED_BUILD_SHA")),
            format!("OS = {}", std::env::consts::OS),
            format!("Inventory = {inventory}"),
        ];
        let mut command = "--inventory".to_owned();
        let result = device.and_then(|d| self.current_report(d));
        if let Some(device) = device {
            let unit = self.report_unit(device);
            let pid = device.product();
            let product = PRODUCTS.get(&pid);
            let model = product.map_or("unknown", |p| p.name);
            lines.push(format!("Model = {model}"));
            if let Some(p) = product {
                lines.push(format!("Catalog model ID = {:04X}", p.model));
            }
            let receiver = unit.filter(|u| u.pid != pid);
            let kind = match device {
                Device::Mouse(id) if receiver.is_none() => {
                    format!("dedicated mouse / {}", route(id).name)
                }
                Device::Mouse(_) => "dedicated mouse / paired receiver".into(),
                Device::Catalog(DOCK) => "dock".into(),
                Device::Catalog(_) if receiver.is_some() => "catalog / paired receiver".into(),
                Device::Catalog(_) => {
                    product.map_or_else(|| "unknown".into(), |p| format!("catalog / {}", p.variant))
                }
            };
            let connection = if let Some(master) = receiver
                && let Some(p) = PRODUCTS.get(&master.pid)
            {
                format!("Radio {pid:04X} via {} ({})", p.name, p.connection_id())
            } else if unit.is_none() {
                match product {
                    Some(p) if p.bluetooth_address() => {
                        format!("{} (selected ID)", p.connection_id())
                    }
                    _ => format!("{pid:04X} (selected ID)"),
                }
            } else if let Some(p) = product {
                p.connection_id()
            } else {
                format!("{pid:04X}")
            };
            lines.push(format!("Connection = {connection}"));
            lines.push(format!("Route = {kind}"));
            let detected = if unit.is_some() {
                "yes"
            } else if !self.hardware.inventory_current || !self.inventory_available() {
                "unknown"
            } else if self.hardware.connected.contains(&device.transport())
                || self.devices.cards.iter().any(|c| c.pid == pid)
            {
                "unresolved"
            } else {
                "no"
            };
            lines.push(format!("Endpoint identified = {detected}"));
            // The SET may have taken effect even if the slot GET timed out.
            // Keep the old bank for expiry checks, never as a fresh reading.
            let switching = self
                .report
                .pending
                .as_ref()
                .is_some_and(|r| r.device == device && r.changes_slot())
                || result.is_some_and(Completed::switch_failed);
            let slot = unit
                .filter(|_| !switching)
                .and_then(|_| self.report_slot(device));
            if device == Device::Mouse(DOCK) && slot.is_some() {
                lines.extend(self.dock_sleep_lines());
            }
            lines.push(format!("Active slot = {}", number(slot)));
            if matches!(device, Device::Catalog(_))
                && !switching
                && unit.is_some()
                && unit == self.hardware.lighting_arrival(pid)
                && let Some(sample) = self.live_frame_counts(pid)
            {
                lines.push(sample.diagnostic());
            }
            // Reuse only diagnostics that accept this exact route. In
            // particular --via supports catalog mice, not paired keyboards.
            if let (Some(p), Some(unit)) = (product, unit)
                && self.devices.current.is_none()
                && !self
                    .devices
                    .cards
                    .iter()
                    .any(|c| c.pid == pid || c.unit.pid == unit.pid)
                && !self
                    .hardware
                    .units
                    .iter()
                    .any(|u| u.pid == pid || u.pid == unit.pid)
            {
                match device {
                    Device::Mouse(id) if unit.pid == device.transport() => {
                        command = format!("--check-device {id:04X}");
                    }
                    Device::Catalog(_)
                        if receiver.is_some() && p.mouse_receiver() && !p.dedicated() =>
                    {
                        command = format!("--read-controls {pid:04X} --via {:04X}", unit.pid);
                    }
                    Device::Catalog(_)
                        if receiver.is_none()
                            && !p.dedicated()
                            && p.variant != "Shared"
                            && (!p.controls.is_empty()
                                || crate::catalog::switchblade::supported(pid)) =>
                    {
                        command = format!("--read-controls {pid:04X}");
                    }
                    _ => {}
                }
            }
        }
        if let Some(result) = result {
            result.append(&mut lines);
        } else {
            lines.push("Operation = inventory".into());
            lines.push("Device status = unknown".into());
        }
        lines.push(format!("Diagnostic = UnSynapsed {command}"));
        lines
    }

    fn preview_device_report(&mut self, device: Option<Device>) {
        let lines = self.report_lines(device);
        let summary = device.and_then(|d| {
            // An unrelated read can fail long after the previous save
            // succeeded. Only pair feedback with a matching operation.
            self.current_report(d)
                .filter(|r| r.has_save_feedback(self.saves.revision()))?;
            match d {
                Device::Mouse(id) => self.last_save_summary(id, Some(Target::Mouse)),
                Device::Catalog(DOCK) => self
                    .last_save_summary(DOCK, Some(Target::Dock))
                    .or_else(|| self.last_save_summary(DOCK, None)),
                Device::Catalog(pid) => self.last_save_summary(pid, None),
            }
        });
        self.report.preview = Some(Preview {
            text: lines.join("\n"),
            summary,
            opening: true,
            copied: false,
        });
    }

    pub(super) fn preview_receiver_report(&mut self, receiver: u16) {
        // Pairing can be opened while the underlying tab shows another unit.
        self.preview_device_report(Some(Device::Catalog(receiver)));
    }

    pub(super) fn device_report_button(&mut self, ui: &mut Ui, pid: Option<u16>) {
        if command(ui, tr("Copy device report")).clicked() {
            self.preview_device_report(self.report_device(pid));
        }
    }
}

fn number(value: Option<u8>) -> String {
    value.map_or_else(|| "unknown".into(), |n| n.to_string())
}

struct Preview {
    text: String,
    // Any local save feedback belongs outside the text sent to the clipboard.
    summary: Option<String>,
    opening: bool,
    copied: bool,
}

impl State {
    pub(super) fn showing(&self) -> bool {
        self.preview.is_some()
    }

    pub(super) fn show(&mut self, ctx: &Context) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        let bounds = ctx.content_rect();
        let dialog = Modal::new(Id::new("device-report"))
            .frame(Frame::new().fill(PANEL).inner_margin(18).stroke(Stroke::new(1., EDGE)))
            .show(ctx, |ui| {
                ui.set_width((bounds.width() - 62.).clamp(200., 560.));
                heading(ui, tr("Device report"));
                let mut scroll = ScrollArea::vertical();
                if std::mem::take(&mut preview.opening) {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll
                    .max_height((bounds.height() - 156.).max(80.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if let Some(summary) = &preview.summary {
                            ui.label(summary);
                            ui.separator();
                        }
                        ui.label(tr("Only the English report below is copied. UnSynapsed won’t read the device again or upload anything."));
                        ui.add_space(6.);
                        Frame::new().inner_margin(10).fill(BG).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.add(Label::new(RichText::new(&preview.text).monospace()).wrap().selectable(true));
                        });
                        ui.add_space(6.);
                        caption(ui, tr("To run the diagnostic separately, exit UnSynapsed from the tray first."));
                    });
                ui.add_space(10.);
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, tr("Copy report"), true) {
                        ctx.copy_text(preview.text.clone());
                        preview.copied = true;
                    }
                    let close = command(ui, tr("Close")).clicked();
                    if preview.copied {
                        ui.colored_label(GREEN, tr("Copied"));
                    }
                    close
                }).inner
            });
        if dialog.inner || dialog.should_close() {
            self.preview = None;
        }
    }
}
