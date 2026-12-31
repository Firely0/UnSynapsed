//! Independently addressed devices share one catalog and control editor.
//! Selecting or searching the catalog does not open a device.
use super::*;
use crate::catalog::{
    power::{self, shared_power},
    saved::{compatible, setting_key, starting_value},
    sensitivity::selected_dpi,
    system::static_frame,
};
mod camera;
pub(super) mod cooling;
mod display;
mod dsp;
pub(super) mod game_haptics;
mod matching;
mod nommo;
mod readout;
pub(super) use readout::{control_value, rate_status, review};
mod savers;
pub(in crate::ui) mod sensor;
mod vibration;
use crate::catalog::calibration::Distances;
use crate::catalog::{Change, Control, PRODUCTS, Readings, Value};
use crate::product::Preferences;
use crate::product::{Preference, StageOptions, preference_key};

#[derive(Default)]
pub(super) struct Browser {
    pub lighting_disabled: bool,
    pub lighting_excluded: std::collections::BTreeSet<String>,
    // A valid empty scan is different from startup or an inventory outage.
    pub(super) inventory_current: bool,
    // Bluetooth identities and receiver slots can return unchanged after
    // an observed absence. Invalidate menu snapshots across that gap.
    pub(super) tray_generation: u64,
    // Verified EQ history is scoped to this editor, never a saved profile.
    pub(super) bluetooth_eq: Option<(Id, crate::catalog::ble::equalizer::History)>,
    // Only for comparing the next successful scan with the worker's retained
    // sessions. Never expose these as connected devices during an outage.
    before_failure: Option<(Vec<u16>, crate::pairing::radio::Routes)>,
    pub units: Vec<crate::catalog::units::Unit>,
    pub arrivals: std::collections::BTreeMap<u16, crate::catalog::units::Unit>,
    #[cfg(target_os = "linux")]
    pub raptors: crate::catalog::display::Ports,
    #[cfg(target_os = "linux")]
    pub raptor: Option<crate::catalog::display::Target>,
    #[cfg(windows)]
    pub owners: crate::catalog::dynamic_lighting::Owners,
    #[cfg(windows)]
    input_checks: std::collections::BTreeMap<
        u16,
        (
            crate::catalog::units::Unit,
            crate::catalog::onboard::local::WindowsSupport,
        ),
    >,
    pub(super) mixer: super::levels::State,
    pub(super) defaults: super::levels::defaults::Defaults,
    pub(super) mic_source: super::levels::MicSource,
    pub(super) rates: (u64, Option<crate::catalog::levels::rates::Reply>),
    pub connected: Vec<u16>,
    pub radios: crate::pairing::radio::Routes,
    // Last inventory only. Seeing a paired child does not grant a control
    // route or authorize a pairing operation.
    pub(super) receiver_slots: std::collections::BTreeMap<u16, crate::pairing::Inventory>,
    pub shared_dock: bool,
    pub paired_routes: std::collections::BTreeSet<u16>,
    pub(super) deferred_mouse: Option<u16>,
    batteries: std::collections::BTreeMap<u16, crate::catalog::Battery>,
    battery_received: std::collections::BTreeMap<u16, std::time::Instant>,
    pub(super) plates: std::collections::BTreeMap<u16, u8>,
    pub lighting_rules: crate::catalog::scenes::adaptive::Status,
    // The worker releases a reset hold on a manual lighting edit. The UI's
    // separate startup guard must still prevent old scenes from resuming.
    pub game_lighting_holds: std::collections::BTreeSet<(u16, crate::catalog::units::Unit)>,
    pub classic_lights: std::collections::BTreeMap<
        crate::catalog::units::Unit,
        crate::catalog::scenes::classic::Ready,
    >,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub desktop_power_capabilities: unsynapsed_base::power_events::Capabilities,
    pub power_rules: crate::catalog::system::follow::Active,
    pub indicators: Option<crate::catalog::system::indicators::Status>,
    pub indicator_audio: Option<crate::catalog::units::Unit>,
    pub screen: Option<Result<Box<crate::catalog::system::screen::View>, String>>,
    pub display_links: Option<crate::catalog::display::Connections>,
    pub oled_profile: Option<(u16, String)>,
    pub displays: Vec<u16>,
    pub oled_progress: Option<crate::catalog::oled::Progress>,
    pub fan_rules: crate::catalog::system::cooling::session::Active,
    pub fan_sessions: crate::catalog::vent::session::Active,
    pub polling: std::collections::BTreeMap<u16, Vec<crate::catalog::polling::Status>>,
    pub selected: Option<u16>,
    // Only an automatic selection may follow a cable that arrives later.
    discovered_selection: Option<u16>,
    queued: Option<u16>,
    // A hotplug can arrive during a save. Consume a new connection once,
    // when the previous operation has finished. Never reopen on every scan.
    pub(super) arriving: Option<u16>,
    pub(super) reading: Option<u16>,
    draft_profile: (u16, String, bool),
    pub(super) refresh_preview: bool,
    drafts: std::collections::BTreeMap<String, Value>,
    draft_seeds: std::collections::BTreeMap<String, Value>,
    stage_draft: Option<(Value, StageOptions)>,
    query: String,
    connected_only: bool,
    configurable: bool,
    family: String,
    pub message: String,
    pub readings: Vec<(Control, Result<Value, String>, Option<Value>)>,
}

// Short filtered lists (and all connected devices) use the page scrollbar.
// Keep the full unfiltered catalog virtualized.
const CATALOG_ROW_HEIGHT: f32 = 51.;
const CATALOG_VISIBLE_ROWS: usize = 6;

fn catalog_list_height(spacing: f32) -> f32 {
    CATALOG_VISIBLE_ROWS as f32 * (CATALOG_ROW_HEIGHT + spacing)
}

// The catalog and the connected inventory use the same selectable device row.
struct DeviceListRow<'a> {
    pid: u16,
    name: &'a str,
    subtitle: &'a str,
    trailing: &'a str,
    online: bool,
    selected: bool,
}

impl DeviceListRow<'_> {
    fn show(&self, ui: &mut Ui, photos: &mut photos::Photos, width: f32) -> bool {
        let (r, response) =
            ui.allocate_exact_size(vec2(width.max(1.), CATALOG_ROW_HEIGHT), Sense::click());
        if self.selected || response.hovered() {
            ui.painter().rect_filled(r, 3, BG);
        }
        if self.selected {
            border(ui, r, 3, GREEN);
        }
        let o = r.left_center();
        let show_photo = r.width() >= 220.;
        ui.painter()
            .with_clip_rect(ui.clip_rect().intersect(r))
            .circle_filled(
                o + vec2(16., 0.),
                3.5,
                if self.online { GREEN } else { EDGE },
            );
        if show_photo {
            let pictured = PRODUCTS.get(&self.pid).is_some_and(|p| {
                photos.draw(
                    ui,
                    p.model,
                    Rect::from_center_size(o + vec2(56., 0.), vec2(54., 41.)),
                )
            });
            if !pictured {
                ui.painter()
                    .circle_stroke(o + vec2(56., 0.), 17., Stroke::new(1., EDGE));
                text(
                    ui,
                    o + vec2(56., 0.),
                    Align2::CENTER_CENTER,
                    "ID",
                    10.,
                    SOFT,
                );
            }
        }
        let left = if show_photo { 97. } else { 28. };
        let trailing_color = if self.selected { GREEN } else { SOFT };
        let trailing = input_line(
            ui,
            self.trailing,
            13.,
            (r.width() * 0.36).min((r.width() - left - 36.).max(1.)),
            trailing_color,
        );
        let right = if self.trailing.is_empty() {
            12.
        } else {
            (trailing.size().x + 24.).max(64.)
        };
        let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(r));
        let labels = painter.with_clip_rect(
            ui.clip_rect()
                .intersect(r.with_max_x((r.right() - right).max(r.left()))),
        );
        let mut elided = trailing.elided;
        for (t, size, y, color) in [(self.name, 14., -9., INK), (self.subtitle, 12., 10., SOFT)] {
            let row = input_line(ui, t, size, r.width() - left - right - 3., color);
            elided |= row.elided;
            labels.galley(o + vec2(left, y - row.size().y * 0.5), row, color);
        }
        if !self.trailing.is_empty() {
            painter.galley(
                r.right_center() - vec2(12. + trailing.size().x, trailing.size().y * 0.5),
                trailing,
                trailing_color,
            );
        }
        if elided {
            response.clone().on_hover_ui(|ui| {
                ui.set_max_width(430.);
                ui.strong(self.name);
                ui.add(Label::new(self.subtitle).wrap());
                if !self.trailing.is_empty() {
                    ui.label(self.trailing);
                }
            });
        }
        response.on_hover_cursor(CursorIcon::PointingHand).clicked()
    }
}

fn read_controls_hint(ui: &mut Ui) {
    caption(
        ui,
        tr(
            "Exit other controllers before reading. Live controls update on selection or when you release a slider.",
        ),
    );
}

fn inventory_row_end(power: Option<crate::catalog::Battery>) -> String {
    match power {
        Some((n, charge)) => charge
            .label()
            .map_or_else(|| format!("{n}%"), |label| format!("{n}% {}", tr(label))),
        None => String::new(),
    }
}

impl Browser {
    /// Opening an offline section seeds controls with examples. They are
    /// neither edits nor saved values until a gesture changes them.
    pub(super) fn profile_draft(&self, pid: u16, name: &str, key: &str) -> Option<Value> {
        if self.draft_profile.0 != pid || self.draft_profile.1 != name {
            return None;
        }
        self.drafts
            .get(key)
            .copied()
            .filter(|v| self.draft_seeds.get(key) != Some(v))
    }

    pub(super) fn inventory_failed(&self) -> bool {
        self.before_failure.is_some()
    }
    pub(super) fn previous_radios(&self) -> &crate::pairing::radio::Routes {
        self.before_failure
            .as_ref()
            .map_or(&self.radios, |(_, radios)| radios)
    }
    // Adding or removing a second device can change the dock's polling
    // limit without a USB replug. Reopen only the affected connections.
    pub(super) fn same_connection(&self, pid: u16, next: &crate::worker::Inventory) -> bool {
        let receiver = next.radios.get(&pid).copied().unwrap_or(pid);
        (receiver != DOCK || self.shared_dock == next.shared_dock)
            && crate::catalog::units::same_arrival(
                pid,
                &self.arrivals,
                self.previous_radios(),
                &next.arrivals,
                &next.radios,
            )
    }

    #[cfg(target_os = "linux")]
    fn lost_raptor(&self, next: &crate::worker::Inventory) -> bool {
        self.raptor.as_ref().map_or_else(
            || self.raptors.usb != next.raptors.usb,
            |t| self.raptors.usb.contains(t) && !next.raptors.usb.contains(t),
        )
    }
    pub(super) fn lost_connections(&self, next: &crate::worker::Inventory) -> Vec<u16> {
        self.before_failure
            .as_ref()
            .map_or(&self.connected, |(ids, _)| ids)
            .iter()
            .copied()
            .filter(|pid| {
                #[cfg(target_os = "linux")]
                if *pid == crate::catalog::display::FAST && self.lost_raptor(next) {
                    return true;
                }
                (!next.usb.contains(pid) && !next.radios.contains_key(pid))
                    || !self.same_connection(*pid, next)
            })
            .collect()
    }
    pub(super) fn forget_profile(&mut self, model: u16, name: &str) {
        let (pid, active, _) = &self.draft_profile;
        if active == name && PRODUCTS.get(pid).is_some_and(|p| p.model == model) {
            self.draft_profile = Default::default();
            self.drafts.clear();
            self.draft_seeds.clear();
            self.stage_draft = None;
            for (_, value, edit) in &mut self.readings {
                *edit = value.as_ref().ok().copied();
            }
        }
    }

    pub(super) fn dock_battery_available(&self, pid: u16) -> bool {
        crate::catalog::scenes::dock::available(
            pid,
            &self.arrivals,
            &self.units,
            &self.radios,
            &self.batteries,
        )
    }
    // A keyboard or mouse can leave its idle dongle enumerated while on
    // USB. Audio receivers may have independent controls (e.g. Kraken V4
    // Pro). Dedicated routes and children of shared receivers are separate.
    fn cable_for_wireless(&self, pid: u16) -> Option<u16> {
        let p = PRODUCTS.get(&pid)?;
        if !matches!(p.family, "Keyboard" | "Mouse")
            || !matches!(p.variant, "Receiver" | "BLE")
            || p.dedicated()
            || self.radios.contains_key(&pid)
        {
            return None;
        }
        let main = PRODUCTS.get(&p.model)?;
        (main.variant == "Main"
            && !main.bluetooth
            && !main.dedicated()
            && main.has_hardware()
            && !self.radios.contains_key(&main.pid)
            && self.connected.contains(&main.pid)
            // A radio-only device can call its dongle Main. A BLE
            // sibling alone is not evidence of a cable connection.
            && (p.variant == "Receiver"
                || PRODUCTS.values().any(|q| q.model == p.model && q.variant == "Receiver")))
        .then_some(main.pid)
    }
    pub(super) fn receiver_beside_cable(&self, pid: u16) -> bool {
        PRODUCTS.get(&pid).is_some_and(|p| p.variant == "Receiver")
            && self.cable_for_wireless(pid).is_some()
    }
    // A model can expose several connection IDs. Keep the current transport
    // when possible, then prefer a connected one over the offline editor.
    pub(super) fn profile_connection(&self, model: u16) -> Option<u16> {
        let usable = |pid: &u16| {
            PRODUCTS
                .get(pid)
                .is_some_and(|p| p.model == model && !p.dedicated() && p.variant != "Shared")
        };
        let current = self.selected.filter(usable);
        current
            .filter(|pid| self.connected.contains(pid))
            .or_else(|| {
                self.connected
                    .iter()
                    .copied()
                    .filter(usable)
                    .min_by_key(|&pid| (self.cable_for_wireless(pid).is_some(), pid))
            })
            .or(current)
            .or_else(|| Some(model).filter(usable))
            .or_else(|| PRODUCTS.keys().copied().find(usable))
    }

    pub(super) fn catalog_charge(&self, pid: u16) -> Option<crate::catalog::Battery> {
        self.batteries.get(&pid).copied()
    }
    pub(super) fn battery_age(&self, pid: u16) -> Option<std::time::Duration> {
        self.battery_received
            .get(&pid)
            .map(std::time::Instant::elapsed)
    }
    pub(super) fn editor_route(&self) -> Option<&'static Route> {
        ROUTES.iter().find(|r| {
            self.connected.contains(&r.pid)
                && (r.paired().is_none() || self.paired_routes.contains(&r.id))
                && !self
                    .receiver_slots
                    .get(&r.pid)
                    .is_some_and(|s| s.asleep(r.paired().unwrap_or(r.pid)))
        })
    }
    #[cfg(windows)]
    pub(super) fn record_input_check(
        &mut self,
        pid: u16,
        result: Result<crate::catalog::onboard::local::WindowsSupport, String>,
    ) -> String {
        self.input_checks.remove(&pid);
        let check = match result {
            Ok(check) => check,
            Err(e) => return e,
        };
        let report = check.summary();
        if let Some(unit) = self.arrival(pid)
            && self.connected.contains(&pid)
            && !self.radios.contains_key(&pid)
        {
            self.input_checks.insert(pid, (unit, check));
        }
        report
    }

    #[cfg(windows)]
    pub(super) fn input_check(
        &self,
        pid: u16,
    ) -> Option<&crate::catalog::onboard::local::WindowsSupport> {
        let (unit, check) = self.input_checks.get(&pid)?;
        (self.connected.contains(&pid)
            && !self.radios.contains_key(&pid)
            && self.arrival(pid) == Some(*unit))
        .then_some(check)
    }

    pub(super) fn arrival(&self, pid: u16) -> Option<crate::catalog::units::Unit> {
        self.arrivals
            .get(self.radios.get(&pid).unwrap_or(&pid))
            .copied()
    }
    pub(super) fn seat_arrival(&self, pid: u16) -> Option<crate::catalog::units::Unit> {
        self.arrival(pid).filter(|unit| {
            self.inventory_current
                && crate::catalog::freyja::supported(pid)
                && unit.pid == pid
                && !unit.bluetooth
                && *unit != unit.persistent()
                && !self.radios.contains_key(&pid)
                && self.connected.iter().filter(|&&p| p == pid).count() == 1
        })
    }
    pub(super) fn lighting_arrival(&self, pid: u16) -> Option<crate::catalog::units::Unit> {
        #[cfg(target_os = "linux")]
        if pid == crate::catalog::display::FAST {
            return self.raptors.lighting_arrival(self.raptor.as_ref());
        }
        self.arrival(pid).filter(|unit| !unit.bluetooth)
    }
    pub(super) fn smart_dimming_arrival(&self, pid: u16) -> Option<crate::catalog::units::Unit> {
        // Unlike the worker's USB list, connected includes radio children.
        // A duplicate child cannot authorize choosing one of its routes.
        if !self.allows_lighting(pid) || self.connected.iter().filter(|&&id| id == pid).count() != 1
        {
            return None;
        }
        crate::worker::smart_dimming_arrival(pid, &self.connected, &self.radios, &self.arrivals)
    }
    pub(super) fn route_charge(&self, id: u16) -> Option<crate::catalog::Battery> {
        let r = route(id);
        if !self.connected.contains(&r.pid)
            || (r.paired().is_some() && !self.paired_routes.contains(&id))
        {
            return None;
        }
        self.batteries.get(&id).copied()
    }
    pub(super) fn dock_route(&self, pid: u16) -> Option<&'static Route> {
        self.paired_routes.iter().map(|&id| route(id)).find(|r| {
            r.model.cable().is_some_and(|wired| wired.pid == pid)
                && self.connected.contains(&r.pid)
                && !r.model.direct_connection(&self.connected)
        })
    }
    // A catalog radio reuses its original dongle's PID. Only the worker's
    // resolved routes can say which receiver is actually carrying it.
    fn radio_receiver(&self, pid: u16) -> Option<&'static crate::catalog::Product> {
        PRODUCTS.get(self.radios.get(&pid)?)
    }
    pub(super) fn inventory_connection(&self, pid: u16) -> String {
        if let Some(r) = self.dock_route(pid) {
            return trf!("{0}  ·  via {1}", format_args!("{pid:04X}"), r.name);
        }
        PRODUCTS.get(&pid).map_or_else(
            || trf!("USB 1532:{0}", format_args!("{pid:04X}")),
            |p| self.connection_info(p),
        )
    }

    pub(super) fn connection_info(&self, p: &crate::catalog::Product) -> String {
        let Some(receiver) = self.radio_receiver(p.pid) else {
            return notice(p.connection_id());
        };
        trf!(
            "{0}  ·  via {1}",
            trf!("Radio {0}", format_args!("{:04X}", p.pid)),
            format_args!("{} ({})", receiver.name, notice(receiver.connection_id()))
        )
    }
    pub(super) fn connection_choice(&self, p: &crate::catalog::Product, main: &str) -> String {
        if let Some(receiver) = self.radio_receiver(p.pid) {
            return trf!(
                "{0}  ·  via {1}",
                format_args!("{:04X}", p.pid),
                receiver.name
            );
        }
        if let Some(route) = self.dock_route(p.pid) {
            return format!("{} {:04X}", tr("Via dock"), route.pid);
        }
        let tag = if p.bluetooth_address() {
            "Bluetooth"
        } else if p.variant == "Main" {
            tr(main)
        } else {
            tr(p.variant)
        };
        format!("{tag} {:04X}", p.pid)
    }
    fn connection_label(&self, p: &crate::catalog::Product) -> std::borrow::Cow<'static, str> {
        if let Some(receiver) = self.radio_receiver(p.pid) {
            return trf!(
                "via {0}",
                format_args!("{} ({:04X})", receiver.name, receiver.pid)
            )
            .into();
        }
        if p.variant == "Monitor" || p.controller_test_only() {
            return p.connection_id().into();
        }
        if p.bluetooth_address() {
            return "Bluetooth".into();
        }
        self.dock_route(p.pid)
            .map_or_else(|| tr(p.variant).into(), |r| trf!("via {0}", r.name).into())
    }
    fn via_dock(&self, pid: u16) -> bool {
        self.dock_route(pid).is_some()
    }
    pub(super) fn connected_models(&self) -> Vec<u16> {
        let mut ids = self.connected.clone();
        for &id in &self.paired_routes {
            if let Some(wired) = route(id).model.cable()
                && self.via_dock(wired.pid)
                && !ids.contains(&wired.pid)
            {
                ids.push(wired.pid);
            }
        }
        ids
    }
    pub(super) fn lighting_opted_out(&self, pid: u16) -> bool {
        if self.lighting_excluded.is_empty() {
            return false;
        }
        let pid = self.dock_route(pid).map_or(pid, |route| route.pid);
        self.lighting_arrival(pid)
            .is_some_and(|unit| self.lighting_excluded.contains(&unit.folder()))
    }

    pub(super) fn lighting_paused(&self, pid: u16) -> bool {
        self.lighting_disabled || self.lighting_opted_out(pid)
    }
    pub(super) fn allows_lighting(&self, pid: u16) -> bool {
        if self.lighting_paused(pid) {
            return false;
        }
        #[cfg(windows)]
        if crate::catalog::dynamic_lighting::blocked(&self.owners, pid).is_some() {
            return false;
        }
        self.connected.contains(&pid)
    }
    pub(super) fn lighting_save_warning(
        &self,
        _pid: u16,
        paused: &'static str,
    ) -> Option<&'static str> {
        if self.lighting_paused(_pid) {
            return Some(paused);
        }
        #[cfg(windows)]
        if let Some(reason) = crate::catalog::dynamic_lighting::blocked(&self.owners, _pid) {
            return Some(tr(reason));
        }
        None
    }
    pub(super) fn refresh(
        &mut self,
        result: Result<crate::worker::Inventory, String>,
        explicit: bool,
    ) {
        self.inventory_current = result.is_ok();
        match result {
            Ok(mut data) => {
                let previous = self.editor_route().map(|r| r.id);
                data.usb.extend(data.radios.keys().copied());
                if self.connected != data.usb
                    || self.radios != data.radios
                    || self.paired_routes != data.paired_routes
                    || self.receiver_slots != data.receiver_slots
                {
                    self.tray_generation = self.tray_generation.wrapping_add(1);
                }
                let changed =
                    previous.is_some_and(|id| !self.same_connection(route(id).pid, &data));
                let was_awake = previous.is_some_and(|pid| self.batteries.contains_key(&pid));
                // The worker retains the selected device's handle while that
                // connection stays present. An unrelated hotplug must not drop
                // its pending edits. Removal still invalidates the whole read.
                #[cfg(target_os = "linux")]
                let explicit = explicit
                    || (self.selected == Some(crate::catalog::display::FAST)
                        && self.lost_raptor(&data));
                let retained = self.selected.is_some_and(|pid| {
                    self.connected.contains(&pid)
                        && data.usb.contains(&pid)
                        && self.same_connection(pid, &data)
                });
                if explicit
                    || self
                        .selected
                        .is_some_and(|pid| self.connected.contains(&pid) && !retained)
                    || (!retained
                        && (self.connected != data.usb
                            || self.radios != data.radios
                            || self.shared_dock != data.shared_dock))
                {
                    self.discovered(Ok(data.usb));
                } else {
                    self.connected = data.usb;
                    self.choose_default();
                }
                #[cfg(target_os = "linux")]
                {
                    if data.raptors.usb.is_empty() {
                        self.raptor = None;
                    }
                    self.raptors = data.raptors;
                }
                self.before_failure = None;
                self.units = data.units;
                #[cfg(windows)]
                self.input_checks.retain(|pid, (unit, _)| {
                    self.connected.contains(pid)
                        && !data.radios.contains_key(pid)
                        && data.arrivals.get(pid) == Some(unit)
                });
                self.arrivals = data.arrivals;
                self.radios = data.radios;
                self.receiver_slots = data.receiver_slots;
                self.shared_dock = data.shared_dock;
                self.paired_routes = data.paired_routes;
                self.deferred_mouse = data.deferred_mouse;
                self.batteries = data.battery;
                let now = std::time::Instant::now();
                self.battery_received = self.batteries.keys().map(|&pid| (pid, now)).collect();
                let current = self.editor_route().map(|r| r.id);
                if changed
                    || previous != current
                    || (!was_awake && current.is_some_and(|pid| self.batteries.contains_key(&pid)))
                {
                    self.arriving = current;
                }
                #[cfg(windows)]
                {
                    self.owners = data.owners;
                }
                self.plates = data.plates;
                if let Some(pid) = self.selected {
                    for (control, value, edit) in &mut self.readings {
                        if *control == Control::ReceiverQuality {
                            *edit = data
                                .receiver_quality
                                .get(&pid)
                                .filter(|_| !self.radios.contains_key(&pid))
                                .copied()
                                .map(Value::ReceiverQuality);
                            *value =
                                edit.ok_or_else(|| "Connection quality unavailable".to_owned());
                        }
                        // An inventory GET cannot confirm that an earlier
                        // temporary mode switch was restored. Keep that
                        // warning until the user rereads the controls.
                        if control.is_battery()
                            && !value.as_ref().is_err_and(|error| {
                                error.starts_with(crate::catalog::sound::RESTORE_FAILED)
                            })
                        {
                            *value = self
                                .batteries
                                .get(&pid)
                                .map(|&(n, c)| Value::Battery(n, c))
                                .ok_or_else(|| "Battery temporarily unavailable".to_owned());
                            // Read-only rows need a matching display value,
                            // including when the initial inspection failed.
                            *edit = value.as_ref().ok().copied();
                        }
                    }
                }
            }
            Err(e) => {
                // The arrival IDs and dock sharing flag already survive a
                // failed scan. Keep the matching routes through repeated errors.
                self.before_failure.get_or_insert_with(|| {
                    (
                        std::mem::take(&mut self.connected),
                        std::mem::take(&mut self.radios),
                    )
                });
                self.discovered(Err(e));
            }
        }
    }
    pub fn discovered(&mut self, result: Result<Vec<u16>, String>) {
        self.bluetooth_eq = None;
        #[cfg(windows)]
        self.input_checks
            .retain(|pid, _| result.as_ref().is_ok_and(|ids| ids.contains(pid)));
        if result.is_err() {
            self.arriving = None;
        }
        self.batteries.clear();
        self.battery_received.clear();
        self.plates.clear();
        self.paired_routes.clear();
        self.radios.clear();
        self.receiver_slots.clear();
        self.message.clear();
        self.screen = None;
        self.display_links = None;
        self.readings.clear();
        self.mixer = Default::default();
        self.rates = Default::default();
        self.connected = result.unwrap_or_else(|e| {
            self.message = e;
            vec![]
        });
        self.choose_default();
    }
    fn choose_default(&mut self) {
        if self.selected != self.discovered_selection || self.connected.is_empty() {
            return;
        }
        let Some(pid) = self.selected.or_else(|| self.connected.first().copied()) else {
            return;
        };
        let mut next = self.cable_for_wireless(pid).unwrap_or(pid);
        if !self.connected.contains(&next)
            && let Some(p) = PRODUCTS.get(&pid)
            && !p.dedicated()
            && matches!(p.family, "Keyboard" | "Mouse")
            && let Some(online) = self.profile_connection(p.model)
            && self.connected.contains(&online)
        {
            next = online;
        }
        if self.selected != Some(next) {
            if self
                .readings
                .iter()
                .any(|(_, saved, edit)| saved.as_ref().ok() != edit.as_ref())
            {
                return;
            }
            self.select(next);
            self.discovered_selection = Some(next);
        }
    }
    pub(super) fn display_connections(&mut self, links: crate::catalog::display::Connections) {
        if self.selected == Some(links.pid)
            && self.connected.contains(&links.pid)
            && crate::catalog::display::supported(links.pid)
        {
            self.display_links = Some(links);
        }
    }

    pub fn received(&mut self, pid: u16, result: Result<Readings, String>) {
        if self.reading == Some(pid) {
            self.reading = None;
        }
        if self.connected.contains(&pid)
            && let Ok(readings) = &result
        {
            for (control, value) in readings {
                if let Ok(Value::Battery(n, charging)) = value {
                    self.batteries.insert(pid, (*n, *charging));
                    self.battery_received.insert(pid, std::time::Instant::now());
                } else if control.is_battery() {
                    // A receiver can stay plugged in after its headset turns off.
                    self.batteries.remove(&pid);
                    self.battery_received.remove(&pid);
                }
            }
        }
        if self.selected != Some(pid) {
            return;
        }
        self.message.clear();
        if result.is_err() {
            self.display_links = None;
        }
        self.refresh_preview = true;
        let drafts = std::mem::take(&mut self.readings);
        self.readings = result
            .unwrap_or_else(|e| {
                self.message = e;
                vec![]
            })
            .into_iter()
            .map(|(control, v)| {
                // Preserve other pending changes only when the device still
                // reports the value on which each edit was based.
                let edit = v.as_ref().ok().map(|&actual| {
                    if control == Control::StreamBrightness {
                        return actual;
                    }
                    drafts
                        .iter()
                        .find_map(|(id, before, next)| {
                            (*id == control && before.as_ref().ok() == Some(&actual))
                                .then_some(*next)
                                .flatten()
                        })
                        .unwrap_or(actual)
                });
                (control, v, edit)
            })
            .collect();
    }
    // A profile selection and a device read can arrive in either order.
    // Only seed the edit buffer. Keep the verified reply for comparisons
    // and write guards, and never treat this as a completed gesture.
    fn display_profile(
        &mut self,
        pid: u16,
        name: &str,
        prefer_saved: bool,
        settings: &std::collections::BTreeMap<String, Value>,
    ) {
        let (prior, selected, prefer) = &self.draft_profile;
        let changed = *prior != pid || selected != name || *prefer != prefer_saved;
        let fresh = std::mem::take(&mut self.refresh_preview);
        if !(changed || fresh && prefer_saved) {
            return;
        }
        if changed {
            self.draft_profile = (pid, name.to_owned(), prefer_saved);
            self.drafts.clear();
            self.draft_seeds.clear();
            self.stage_draft = None;
        }
        for (c, result, edit) in &mut self.readings {
            let base = result.as_ref().ok().copied();
            if !changed && *edit != base {
                continue;
            }
            *edit = base.map(|value| {
                if prefer_saved
                    && !c.read_only()
                    && *c != Control::StreamBrightness
                    && let Some(&saved) = settings.get(&setting_key(*c))
                    && compatible(pid, saved, value, *c)
                {
                    return saved;
                }
                value
            });
        }
    }

    pub(super) fn discard_read(&mut self, pid: u16) {
        if self.reading == Some(pid) {
            self.reading = None;
            if self.selected == Some(pid) && self.message == "Waiting for the device…" {
                self.message = "The device or profile changed. Read controls again.".into();
            }
        }
    }

    pub(super) fn pending_read(&self, pid: u16) -> bool {
        self.queued == Some(pid) || self.reading.is_some()
    }
    pub(super) fn queue_read(&mut self, pid: u16) {
        if self.selected == Some(pid) {
            self.rates = Default::default();
        }
        if self.selected == Some(pid)
            && self.connected.contains(&pid)
            && self.reading != Some(pid)
            && PRODUCTS.get(&pid).is_some_and(|p| {
                !p.dedicated()
                    && p.variant != "Shared"
                    && (!p.controls.is_empty()
                        || crate::catalog::onboard::spec(pid).is_some_and(|s| s.slots > 1))
            })
        {
            self.queued = Some(pid);
        }
    }
    pub(super) fn started(&mut self, pid: u16) {
        self.reading = Some(pid);
        if self.queued == Some(pid) {
            self.queued = None;
        }
    }
    #[cfg(target_os = "linux")]
    pub(super) fn separate_raptors(&self) -> bool {
        self.raptors.usb.len() > 1
            || (!self.raptors.usb.is_empty() && (self.raptor.is_some() || self.raptors.panels > 1))
    }
    #[cfg(target_os = "linux")]
    pub(super) fn select_raptor(&mut self, target: crate::catalog::display::Target) {
        self.raptor = Some(target);
        self.drafts.clear();
        self.draft_seeds.clear();
        self.draft_profile = Default::default();
        self.selected = None;
        self.select(crate::catalog::display::FAST);
    }
    pub fn select(&mut self, pid: u16) {
        self.discovered_selection = None;
        if self.selected != Some(pid) {
            self.bluetooth_eq = None;
            self.queued = None;
            self.message.clear();
            self.screen = None;
            self.display_links = None;
            self.readings.clear();
            self.mixer = Default::default();
            self.rates = Default::default();
            self.selected = Some(pid);
        }
    }

    fn summary(&self, p: &crate::catalog::Product) -> String {
        format!(
            "{}  ·  {}  ·  {}",
            tr(p.family),
            self.connection_label(p),
            support_text(p)
        )
    }

    fn matches_catalog(&self, p: &crate::catalog::Product, term: &str) -> bool {
        use crate::i18n::search_key;
        term.is_empty()
            || search_key(&format!(
                "razer {} {} {:04x} {:04x} {} {} {}",
                p.name,
                p.connection_id(),
                p.pid,
                p.model,
                p.family,
                self.connection_label(p),
                p.support()
            ))
            .contains(term)
            || (Language::current() != Language::English
                && search_key(&self.summary(p)).contains(term))
            || p.matches_setting(term)
            || product_page::settings::matches_extra(p, term)
    }

    fn list(&mut self, ui: &mut Ui, photos: &mut photos::Photos) {
        heading(ui, tr("Device catalog"));
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.query)
                    .hint_text(tr("Search product, device ID or control"))
                    .desired_width(ui.available_width() - 174.),
            );
            ComboBox::from_id_salt("category")
                .width(158.)
                .selected_text(if self.family.is_empty() {
                    tr("All categories")
                } else {
                    tr(&self.family)
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.family, String::new(), tr("All categories"));
                    for family in PRODUCTS
                        .values()
                        .map(|p| p.family)
                        .collect::<std::collections::BTreeSet<_>>()
                    {
                        ui.selectable_value(&mut self.family, family.into(), tr(family));
                    }
                });
        });
        ui.horizontal(|ui| {
            check_option(ui, &mut self.connected_only, tr("Connected"));
            check_option(ui, &mut self.configurable, tr("With controls"));
        });
        let term = crate::i18n::search_key(&self.query);
        let term = term.strip_prefix("0x").unwrap_or(&term);
        let component = crate::catalog::components::search(term);
        let mut rows = vec![];
        for p in PRODUCTS.values() {
            if self.configurable && !p.has_controls() {
                continue;
            }
            if !self.family.is_empty() && self.family != p.family {
                continue;
            }
            let connected = self.connected.contains(&p.pid)
                || self.via_dock(p.pid)
                || self.units.iter().any(|u| u.pid == p.pid);
            if self.connected_only && !connected {
                continue;
            }
            if let Some((_, pid)) = component {
                if p.pid != pid {
                    continue;
                }
            } else if !self.matches_catalog(p, term) {
                continue;
            }
            rows.push((!connected, p.name, p.pid));
        }
        if !self.configurable && self.family.is_empty() {
            for &pid in &self.connected {
                if !PRODUCTS.contains_key(&pid) && format!("unknown 1532:{pid:04x}").contains(term)
                {
                    rows.push((false, tr("Unknown device"), pid));
                }
            }
        }
        rows.sort_unstable();
        if let Some((component, controls)) = component {
            caption(
                ui,
                trf!(
                    "USB 1532:{0} identifies a component. Controls require a separate connection (1532:{1}).",
                    format!("{component:04X}"),
                    format!("{controls:04X}")
                ),
            );
        }
        caption(
            ui,
            trf!(
                "{0} connection IDs  •  {1} products in the UnSynapsed catalog",
                rows.len(),
                PRODUCTS.values().filter(|p| p.variant == "Main").count()
            ),
        );
        if rows.is_empty() {
            ui.label(tr("No devices match these filters."));
            return;
        }
        let direct = self.connected_only || rows.len() <= CATALOG_VISIBLE_ROWS;
        let height = catalog_list_height(ui.spacing().item_spacing.y);
        let scroll = ScrollArea::vertical()
            .id_salt((
                "device-list",
                &term,
                &self.family,
                self.configurable,
                self.connected_only,
            ))
            .min_scrolled_height(height)
            .max_height(height)
            .auto_shrink([false, false]);
        let mut draw_rows = |ui: &mut Ui, range: std::ops::Range<usize>| {
            for idx in range {
                let (offline, name, pid) = rows[idx];
                let sub = PRODUCTS
                    .get(&pid)
                    .map_or_else(|| tr("Unregistered").into(), |p| self.summary(p));
                let trailing = if self.via_dock(pid) {
                    tr("Dock").into()
                } else {
                    format!("{pid:04X}")
                };
                let width = ui.available_width() - 10.;
                if (DeviceListRow {
                    pid,
                    name,
                    subtitle: &sub,
                    trailing: &trailing,
                    online: !offline,
                    selected: self.selected == Some(pid),
                })
                .show(ui, photos, width)
                {
                    self.select(pid);
                }
            }
        };
        if direct {
            draw_rows(ui, 0..rows.len());
        } else {
            // The centered grid starts its auto-height children at zero.
            // A max_height alone lets the nested ScrollArea collapse to a
            // single row. Reserve an actual viewport before virtualizing.
            let width = ui.available_width();
            ui.allocate_ui_with_layout(vec2(width, height), Layout::top_down(Align::Min), |ui| {
                ui.set_min_height(height);
                scroll.show_rows(ui, CATALOG_ROW_HEIGHT, rows.len(), draw_rows);
            });
        }
    }
}

impl App {
    pub(super) fn bluetooth_scan_button(&mut self, ui: &mut Ui) {
        if self.devices.current.is_some() {
            if command(ui, tr("All devices")).clicked() {
                self.change_device(units::Destination::Primary(None));
            }
            return;
        }
        if primary(
            ui,
            tr("Scan paired Bluetooth"),
            !self.stopped && self.scan.is_none() && self.pending.is_none(),
        ) {
            self.send(Job::ScanBluetooth);
        }
        if self.devices.paired_scan.is_some() {
            caption(ui, tr("Checking paired Bluetooth devices…"));
        } else if let Some(error) = &self.devices.paired_error
            && error != &self.hardware.message
        {
            caption(ui, notice(error));
        }
    }
    // Do not steal an open editor if a second transport becomes available.
    pub(super) fn poll_controls(&mut self, ctx: &Context) {
        if self.online {
            self.hardware.arriving = None;
        } else if let Some(id) = self.hardware.arriving
            && !self.stopped
            && !self.closing
            && self.pending.is_none()
            && self.confirmation.is_none()
            && !self.writes.in_progress()
            && !self.pair.busy()
            && self.onboard.is_none()
            && self.recorder.is_none()
            && !ctx.input(|i| i.pointer.primary_down())
        {
            self.hardware.arriving = None;
            if self.hardware.editor_route().is_some_and(|r| r.id == id) && self.save_profile_edits()
            {
                self.send(Job::Open(id));
                return;
            }
        }
        let Some(pid) = self.hardware.queued else {
            return;
        };
        // A queued refresh must not cancel the held DPI gesture between detents.
        if self.fly_controls_pid(pid) {
            return;
        }
        if self.stopped
            || self.closing
            || self.page != Screen::Product
            || self.hardware.selected != Some(pid)
            || !self.hardware.connected.contains(&pid)
        {
            self.hardware.queued = None;
            return;
        }
        if self.pending.is_some()
            || self.confirmation.is_some()
            || self.pair.busy()
            || self.switching_busy()
            || self.recorder.is_some()
            || self.onboard.is_some()
            || self.writes.in_progress()
            || ctx.input(|i| i.pointer.primary_down())
            || self.product.memory_busy()
        {
            return;
        }
        self.hardware.queued = None;
        // Auto reads must not turn off an explicitly armed local remap.
        if self.playback.get(&pid).is_some_and(|s| s.blocks_inspect()) {
            self.hardware.message = "Stop local replacement to refresh hardware settings.".into();
            return;
        }
        self.send(Job::Inspect(pid));
    }
    pub(super) fn refresh_devices(&mut self) {
        self.studio.retry();
        if self.pending.is_some() || self.scan.is_some() || self.writes.in_progress() {
            return;
        }
        if self.page == Screen::Product {
            self.discover();
            if let Some(pid) = self.hardware.selected {
                self.hardware.queue_read(pid);
            }
        } else if self.online {
            self.discover();
            self.read_assignments();
        } else {
            self.detect_devices();
        }
    }
    pub(super) fn detect_devices(&mut self) {
        self.discover();
        self.connect_after_scan = self.scan.is_some();
    }

    pub(super) fn discover(&mut self) {
        if self.scan.is_some() {
            return;
        }
        match self.worker.submit(Job::Discover) {
            Ok(id) => {
                self.scan = Some(id);
                self.hardware.message = "Checking USB devices…".into();
            }
            Err(_) => self.worker_stopped(),
        }
    }
    pub(super) fn hardware_page(&mut self, ui: &mut Ui) {
        ui.add_space(20.);
        let width = (ui.available_width() - 32.).clamp(1., 1220.);
        centered_card_grid(ui, width, |ui| {
            shared_card_columns(ui, 2, true, |ui, column| {
                if column == 0 {
                    card(ui, |ui| self.connected_devices(ui));
                    card(ui, |ui| self.hardware.list(ui, &mut self.photos));
                    self.wifi_lights(ui);
                } else {
                    card(ui, |ui| {
                        if let Some(pid) = self.hardware.selected {
                            self.device_detail(ui, pid);
                        } else {
                            heading(ui, tr("Select a device"));
                            caption(
                                ui,
                                tr(
                                    "Choose a model on the left to check its connections and available controls.",
                                ),
                            );
                        }
                    });
                }
            });
        });
    }

    fn connected_devices(&mut self, ui: &mut Ui) {
        heading(ui, tr("Connected hardware"));
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Rescan USB")).clicked() {
                self.discover()
            }
            self.bluetooth_scan_button(ui);
            self.device_report_button(ui, self.hardware.selected);
        });
        let mut stop = None;
        for status in self.hardware.polling.values().flatten() {
            let rule = status.rule;
            ui.horizontal_wrapped(|ui| {
                caption(
                    ui,
                    format!("{} · {}", PRODUCTS[&rule.pid].name, rate_status(status)),
                );
                if primary(ui, tr("Stop switching"), self.pending.is_none()) {
                    stop = Some(Job::StopRate(rule.pid, status.slot));
                }
            });
        }
        if let Some(job) = stop {
            self.send(job);
        }
        if self.hardware.inventory_current
            && self.inventory_available()
            && self.hardware.connected.is_empty()
            && self.devices.cards.is_empty()
        {
            caption(
                ui,
                tr("No devices detected. Browse offline or reconnect a device."),
            );
        }
        let mut target = None;
        for card in &self.devices.cards {
            let name = card.title();
            let trailing = inventory_row_end(card.charge);
            let current = self.devices.current.is_some_and(|(u, _)| u == card.unit);
            let clicked = ui
                .push_id(("connected-unit", card.unit, card.pid), |ui| {
                    let width = ui.available_width();
                    DeviceListRow {
                        pid: card.pid,
                        name: &name,
                        subtitle: &card.connection,
                        trailing: &trailing,
                        online: true,
                        selected: current,
                    }
                    .show(ui, &mut self.photos, width)
                })
                .inner;
            if clicked {
                target = Some(units::Destination::Device(card.unit, card.pid));
            }
        }
        if self.devices.current.is_none() {
            for pid in self.hardware.connected_models() {
                let name = PRODUCTS.get(&pid).map_or(tr("Unknown"), |p| p.name);
                let dock = self.hardware.dock_route(pid);
                let id = dock.map_or(pid, |r| r.id);
                let power = if self.hardware.paired_routes.contains(&pid) {
                    None // The charge belongs to the mouse, not the receiver.
                } else if self.online && id == self.pid {
                    self.snap.battery.map(|level| (level, self.snap.charging))
                } else {
                    self.hardware.batteries.get(&id).copied()
                };
                let subtitle = self.hardware.inventory_connection(pid);
                let trailing = inventory_row_end(power);
                if ui
                    .push_id(("connected-pid", pid), |ui| {
                        let width = ui.available_width();
                        DeviceListRow {
                            pid,
                            name,
                            subtitle: &subtitle,
                            trailing: &trailing,
                            online: true,
                            selected: self.hardware.selected == Some(pid),
                        }
                        .show(ui, &mut self.photos, width)
                    })
                    .inner
                {
                    self.hardware.select(pid);
                }
            }
        }
        if let Some(dest) = target {
            self.change_device(dest);
        }
        if !self.hardware.message.is_empty() {
            ui.label(notice(&self.hardware.message));
        }
    }
    fn device_detail(&mut self, ui: &mut Ui, pid: u16) {
        let Some(p) = PRODUCTS.get(&pid) else {
            heading(ui, &trf!("USB 1532:{0}", format_args!("{pid:04X}")));
            caption(
                ui,
                tr("Unknown device. No configuration commands are available."),
            );
            return;
        };
        let (photo, _) = ui.allocate_exact_size(vec2(ui.available_width(), 139.), Sense::hover());
        if !self.photos.draw(ui, p.model, photo.shrink(5.)) {
            self.artwork
                .device_symbol(ui, p.family, photo.center(), 54.);
        }
        product_heading(ui, p.name);
        let target = product_page::settings::Hit::find(p, &self.hardware.query);
        if let Some(hit) = target {
            hit.caption(ui);
        }
        if self.devices.current.is_none() && self.devices.cards.iter().any(|c| c.pid == pid) {
            let mut chosen = None;
            for card in self.devices.cards.iter().filter(|c| c.pid == pid) {
                if command(ui, card.title()).clicked() {
                    chosen = Some(card.unit);
                }
            }
            if let Some(unit) = chosen {
                self.change_device(match target {
                    Some(hit) => units::Destination::Setting(unit, pid, hit),
                    None => units::Destination::Device(unit, pid),
                });
            }
            return;
        }
        if pid == 0x301 {
            self.wifi.hue.launcher(ui);
            return;
        }
        if crate::catalog::room_lights::supported(pid) {
            caption(ui, tr("Wi-Fi lights"));
            if primary(ui, tr("Add WiFi Device"), true) {
                self.wifi.open = true;
            }
            for i in 0..self.wifi.lights.len() {
                let light = self.wifi.lights[i];
                if light.pid == pid
                    && command(ui, trf!("Open {0}", self.wifi.lights.title(light))).clicked()
                {
                    self.open_light(ui.ctx(), light);
                }
            }
            return;
        }
        if crate::pairing::is_receiver(pid) && !self.hardware.radios.contains_key(&pid) {
            self.receiver_summary(ui, pid);
            if command(ui, tr("Open Pairing Utility")).clicked() {
                self.pair.receiver_for(pid);
            }
        }
        let paired = self.hardware.dock_route(pid);
        let online = self.hardware.connected.contains(&pid) || paired.is_some();
        caption(
            ui,
            if let Some(r) = paired {
                trf!(
                    "Mouse   ·   Connected via {0}   ·   1532:{1}",
                    r.name,
                    format_args!("{:04X}", r.pid)
                )
            } else {
                let id = self.hardware.connection_info(p);
                format!(
                    "{}   ·   {id}   ·   {}",
                    tr(p.family),
                    if online {
                        tr("Connected")
                    } else {
                        tr("Offline")
                    }
                )
            },
        );
        if p.controller_test_only() {
            ui.separator();
            caption(ui, support_text(p));
            if primary(ui, tr("Test inputs"), true) {
                self.open_product(pid);
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for alt in PRODUCTS.values().filter(|q| q.model == p.model) {
                if ui
                    .selectable_label(
                        alt.pid == pid,
                        self.hardware.connection_choice(alt, "Primary"),
                    )
                    .clicked()
                {
                    self.hardware.select(alt.pid);
                }
            }
        });
        wireless::compatible_receivers(ui, p.model);
        if p.variant == "Shared" {
            if let Some(children) = crate::pairing::fixed_children(pid) {
                for id in children {
                    let device = &PRODUCTS[&id];
                    if ui
                        .selectable_label(
                            false,
                            format!(
                                "{}  ·  {}",
                                device.name,
                                self.hardware.connection_info(device)
                            ),
                        )
                        .clicked()
                    {
                        self.hardware.select(id);
                    }
                }
                if online && !self.hardware.radios.values().any(|&rx| rx == pid) {
                    caption(ui, tr("Wake the paired device and refresh."));
                }
                return;
            }
            caption(
                ui,
                if p.bluetooth_address() {
                    tr(
                        "Two earbud models share this Bluetooth ID. Connect the USB receiver to change settings.",
                    )
                } else {
                    tr(
                        "Several products share this receiver. Individual device routing is unavailable.",
                    )
                },
            );
            return;
        }
        if self.hardware.selected != Some(pid) {
            return;
        }
        ui.separator();
        if Screen::dedicated(pid).is_some() {
            if command(ui, tr("Open device editor")).clicked() {
                if let Some(r) = paired
                    && (!self.online || self.pid != r.id)
                {
                    self.send(Job::Open(r.id));
                }
                self.open_catalog_target(pid, target);
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if primary(ui, tr("Open device page"), true) {
                self.open_catalog_target(pid, target);
            }
            if !p.controls.is_empty() {
                self.read_controls_button(ui, pid);
            }
        });
        if crate::catalog::gamepad::input::supported(pid) && ui.link(tr("Test inputs")).clicked() {
            self.open_product(pid);
            if self.page == Screen::Product && self.product.opened(pid) {
                self.open_section(p.tabs().len() - 1);
            }
        }
        if p.controls.is_empty() {
            let support;
            caption(
                ui,
                if crate::catalog::onboard::bluetooth(pid)
                    || crate::catalog::onboard::spec(pid).is_some()
                {
                    tr("Open the memory chip next to the profile menu to read onboard profiles.")
                } else if crate::catalog::switchblade::supported(pid) {
                    tr(
                        "Open Customize for the ten dynamic keys or Display for the key icons and trackpad LCD.",
                    )
                } else if pid == crate::catalog::emote::PID {
                    tr("Microphone display")
                } else if crate::catalog::levels::standalone(pid) {
                    tr("System audio")
                } else if p.has_hardware() {
                    tr("Pairing is available on this connection. Other options are stored locally.")
                } else if p.bluetooth || matches!(p.variant, "Xbox" | "PS" | "Monitor") {
                    support = support_text(p);
                    &support
                } else {
                    tr(
                        "Hardware changes are unavailable on this connection. Open the device page for local options.",
                    )
                },
            );
            connection_guide(ui, p);
            return;
        }
        ui.label(support_text(p));
        read_controls_hint(ui);
        // Keep the selected device's full control list out of the way until
        // the user asks for it. Scope the disclosure ID to the device so each
        // device remembers its own expanded/collapsed state.
        ui.push_id(("hardware-device-controls", pid), |ui| {
            ui.collapsing(tr("Additional controls"), |ui| {
                self.product_controls_with_header(ui, pid, None, None);
            });
        });
    }
    pub(super) fn save_display_mode(&mut self, pid: u16, name: String, n: u8) {
        let Some(p) = PRODUCTS.get(&pid) else { return };
        let mut next = self.library.clone();
        let profiles = next.products.entry(p.model).or_default();
        if profiles.selected != name {
            return;
        }
        let field = crate::catalog::oled::Setting::Active;
        let key = setting_key(Control::Oled(field));
        let value = Value::Oled(field, n);
        save_setting(profiles, name, pid, key, value, StageOptions::default());
        if let Err(e) = self.commit_library(next) {
            self.info(format!(
                "Display updated. The local profile could not be saved. {e}"
            ));
        }
    }

    // Use only the selected device's successful polling reading. The same
    // predicate controls both the heading and removal of the old caption.
    pub(super) fn polling_header_saved(&self, pid: u16, tab: &str) -> Option<(u8, u16)> {
        if self.hardware.selected != Some(pid)
            || !self.hardware.connected.contains(&pid)
            || self.polling_preview(pid)
            || self.polling_profile_pending(pid)
            || self.hardware.pending_read(pid)
        {
            return None;
        }
        let mut readings = self
            .hardware
            .readings
            .iter()
            .filter_map(|(c, result, next)| {
                if c.tab_for(pid) == tab
                    && control_group(*c) == "Polling Rate"
                    && matches!(result, Ok(Value::Polling(_)))
                    && matches!(next, Some(Value::Polling(_)))
                {
                    c.saved_polling()
                } else {
                    None
                }
            });
        let saved = readings.next()?;
        readings.next().is_none().then_some(saved)
    }

    /// Compose a master slider from the existing fixed catalog LED editors.
    /// No new hardware control or profile preference is introduced.
    pub(in crate::ui) fn fixed_zone_brightness(
        &mut self,
        ui: &mut Ui,
        p: &crate::catalog::Product,
    ) {
        use crate::catalog::quick_lighting::{Plan, fixed_brightness_controls};
        let pid = p.pid;
        let controls = fixed_brightness_controls(pid);
        let online = self.hardware.connected.contains(&pid);
        let preview = self.catalog_preview(pid);
        let local = !online || preview;
        let fallback = crate::product::Profiles::default();
        let profiles = self.library.products.get(&p.model).unwrap_or(&fallback);
        let name = profiles.selected.clone();
        let settings = editor_settings(profiles, p);
        let same_read = self.hardware.selected == Some(pid);
        if same_read || self.hardware.readings.is_empty() {
            let prefer_saved = preview || (self.product.opened(pid) && self.product.preview);
            self.hardware
                .display_profile(pid, &name, prefer_saved, &settings);
        }
        let mut actual = Vec::new();
        let mut levels = Vec::new();
        for &c in &controls {
            let row = same_read
                .then(|| self.hardware.readings.iter().find(|(k, _, _)| *k == c))
                .flatten();
            if let Some((_, Ok(Value::Brightness(old)), Some(Value::Brightness(next)))) = row {
                actual.push((c, Value::Brightness(*old)));
                levels.push((c, *next));
            } else if local && self.hardware.readings.is_empty() {
                let key = setting_key(c);
                let initial = self
                    .hardware
                    .drafts
                    .get(&key)
                    .copied()
                    .or_else(|| settings.get(&key).copied())
                    .or_else(|| starting_value(pid, c));
                if let Some(Value::Brightness(raw)) = initial {
                    levels.push((c, raw));
                }
            }
        }
        let arrival = self.hardware.lighting_arrival(pid);
        let ready = !self.hardware.lighting_paused(pid)
            && self.pending.is_none()
            && self.confirmation.is_none()
            && levels.len() == controls.len()
            && !levels.is_empty()
            && (local
                || (same_read
                    && arrival.is_some()
                    && self.hardware.allows_lighting(pid)
                    && !self.hardware.pending_read(pid)
                    && actual.len() == controls.len()));
        // Keep a drag inside this widget. The individual editors must never
        // pick up a half-finished gesture or a change that failed to save.
        let id = ui
            .id()
            .with(("fixed-zone-master", pid, &name, local, arrival));
        if ready && let Some(preview) = held_preview(ui, id, &levels) {
            levels = preview;
        }
        let before = levels.clone();
        let mut on = levels.iter().any(|(_, raw)| *raw != 0);
        let mut percent = if levels.is_empty() {
            0
        } else {
            (levels
                .iter()
                .map(|(_, raw)| i32::from(crate::brightness::percent(*raw)))
                .sum::<i32>()
                + levels.len() as i32 / 2)
                / levels.len() as i32
        };
        let mixed = levels
            .windows(2)
            .any(|w| crate::brightness::percent(w[0].1) != crate::brightness::percent(w[1].1));
        let (toggled, changed) = ui
            .add_enabled_ui(ready, |ui| {
                brightness_fields(ui, &mut on, &mut percent, Some(33))
            })
            .inner;
        if mixed {
            caption(
                ui,
                tr(
                    "Brightness differs by zone. Choose a level for all zones or edit them individually.",
                ),
            );
        }
        if !ready && !local {
            caption(ui, tr("Read the live brightness levels first"));
        }
        if ready && (toggled || changed) {
            let raw = if on {
                crate::brightness::level(percent as u8)
            } else {
                0
            };
            for (_, value) in &mut levels {
                *value = raw;
            }
        }
        let completed = ui
            .add_enabled_ui(ready, |ui| {
                completed_edit(ui, id, before, levels.clone()).is_some()
            })
            .inner;
        if completed && let Some(&(_, raw)) = levels.first() {
            let plan = if !local && actual.iter().any(|(_, v)| *v != Value::Brightness(raw)) {
                match Plan::fixed_brightness(pid, &actual, raw) {
                    Ok(plan) => Some(plan),
                    Err(error) => {
                        self.hardware.message = error.to_string();
                        return;
                    }
                }
            } else {
                None
            };
            let mut next = self.library.clone();
            let profiles = next.products.entry(p.model).or_default();
            for &(c, raw) in &levels {
                save_setting(
                    profiles,
                    name.clone(),
                    pid,
                    setting_key(c),
                    Value::Brightness(raw),
                    StageOptions::default(),
                );
            }
            if next != self.library && !self.update_library(next) {
                return;
            }
            for &c in &controls {
                if let Some((_, _, edit)) = self
                    .hardware
                    .readings
                    .iter_mut()
                    .find(|(k, _, _)| same_read && *k == c)
                {
                    *edit = Some(Value::Brightness(raw));
                } else if local {
                    self.hardware
                        .drafts
                        .insert(setting_key(c), Value::Brightness(raw));
                }
            }
            if let Some(plan) = plan {
                self.send(Job::QuickLighting(plan));
            } else {
                self.saved_locally(pid, false);
            }
        }
        self.individual_brightness_controls(ui, pid, &controls, false, true);
    }

    /// The master supplies its exact targets. Do not rediscover a second
    /// set of controls from the entire hardware group inside the disclosure.
    /// A controller with multiple physical ports can expose the disclosure
    /// even when only one port is currently occupied.
    pub(in crate::ui) fn individual_brightness_controls(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        controls: &[Control],
        independent: bool,
        ready: bool,
    ) {
        if controls.len() < 2 && !independent {
            return;
        }
        ui.separator();
        expandable_subcard(ui, "Individual zone controls", None, |ui| {
            if ready && !controls.is_empty() {
                self.product_controls_subset(
                    ui,
                    pid,
                    Some(("Lighting", "Brightness")),
                    None,
                    Some(controls),
                );
            } else {
                caption(ui, tr("Read the live brightness levels first"));
            }
        });
    }

    fn read_controls_button(&mut self, ui: &mut Ui, pid: u16) {
        if primary(
            ui,
            tr("Read controls"),
            self.hardware.connected.contains(&pid) && self.pending.is_none(),
        ) {
            self.send(Job::Inspect(pid));
        }
    }

    /// The switch can change without reconnecting. The engine independently
    /// checks every settings write, including jobs started outside this page.
    pub(super) fn keyboard_mode_ready(
        &mut self,
        ui: &mut Ui,
        p: &crate::catalog::Product,
        retry: bool,
    ) -> bool {
        if !p.controls.contains(&Control::KeyboardMode)
            || !self.hardware.connected.contains(&p.pid)
            || self.catalog_preview(p.pid)
        {
            return true;
        }
        let observed = self
            .hardware
            .readings
            .iter()
            .find_map(|(c, v, _)| match (c, v) {
                (Control::KeyboardMode, Ok(Value::WindowsMode(w)))
                    if self.hardware.selected == Some(p.pid) =>
                {
                    Some(*w)
                }
                _ => None,
            });
        match observed {
            Some(true) => return true,
            _ if self.hardware.reading == Some(p.pid) => {
                loading_row(ui, tr("Reading device settings…"));
                return false;
            }
            Some(false) => {
                caption(ui, trf!("On device · {0}", "Mac"));
                caption(
                    ui,
                    tr("Set the keyboard switch to Windows and read controls again."),
                );
            }
            None => caption(
                ui,
                tr(
                    "Could not read the Windows / Mac switch. Check the switch and read controls again.",
                ),
            ),
        }
        if retry && primary(ui, tr("Read controls"), self.pending.is_none()) {
            self.send(Job::Inspect(p.pid));
        }
        false
    }
    pub(super) fn product_controls(&mut self, ui: &mut Ui, pid: u16, filter: Option<(&str, &str)>) {
        if filter.is_none()
            && (self.hardware.selected == Some(pid) || self.hardware.readings.is_empty())
        {
            read_controls_hint(ui);
            self.read_controls_button(ui, pid);
        }
        self.product_controls_with_header(ui, pid, filter, None);
    }

    pub(in crate::ui) fn product_controls_with_header(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        filter: Option<(&str, &str)>,
        header: Option<(Control, CardHeaderSwitch)>,
    ) {
        self.product_controls_subset(ui, pid, filter, header, None);
    }

    pub(in crate::ui) fn keyboard_effect_control(&mut self, ui: &mut Ui, pid: u16, c: Control) {
        self.filtered_controls(ui, pid, Some(("Lighting", "Effects")), None, None, Some(c));
    }

    fn product_controls_subset(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        filter: Option<(&str, &str)>,
        header: Option<(Control, CardHeaderSwitch)>,
        subset: Option<&[Control]>,
    ) {
        self.filtered_controls(ui, pid, filter, header, subset, None);
    }

    fn filtered_controls(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        filter: Option<(&str, &str)>,
        header: Option<(Control, CardHeaderSwitch)>,
        subset: Option<&[Control]>,
        keyboard_effect: Option<Control>,
    ) {
        let p = &PRODUCTS[&pid];
        if self.hardware.selected != Some(pid) && !self.hardware.readings.is_empty() {
            // display_profile updates the edit buffer in place. Never seed it
            // with another device's settings during a page change.
            caption(ui, tr("Read the device to check its current settings."));
            return;
        }
        if pid == crate::catalog::emote::reference::AUDIO
            && filter.is_none_or(|(tab, title)| {
                tab == "Mic" && matches!(title, "Microphone" | "USB microphone")
            })
        {
            self.emote_audio_references(ui, pid, true);
        }
        // Devices & Modules lists controls without the product page's
        // group filter. Do not expose a second editor for the same motion rule.
        let local_dim = self.prefer_local_dimming(p);
        let wheel_card = filter == Some(("Customize", "Scroll Wheel"));
        let power_card = matches!(
            filter,
            Some((
                "Power",
                "Wireless Power Saving"
                    | "Low Power Mode"
                    | "Dim Lighting"
                    | "Low Battery Warning Display"
            ))
        );
        let performance_card = p.family == "Mouse"
            && matches!(
                filter,
                Some(("Performance", "Sensitivity" | "Polling Rate"))
            );
        let online = self.hardware.connected.contains(&pid);
        let preview = self.catalog_preview(pid);
        let polling_preview = self.polling_preview(pid);
        let polling_pending = self.polling_profile_pending(pid);
        let header_saved = filter.and_then(|(tab, group)| {
            (group == "Polling Rate")
                .then(|| self.polling_header_saved(pid, tab))
                .flatten()
        });
        let fallback = crate::product::Profiles::default();
        let profiles = self.library.products.get(&p.model).unwrap_or(&fallback);
        let name = profiles.selected.clone();
        let preferences = [false, true].map(|mode| {
            let family = crate::catalog::calibration::Family::for_pid(pid)?;
            profiles
                .preferences
                .get(&name)
                .and_then(|prefs| saved_tracking(prefs, mode))
                .filter(|v| family.supports(*v))
        });
        let mut saved_options = profiles
            .stage_options
            .get(&name)
            .and_then(|s| s.get(&pid))
            .cloned();
        if crate::catalog::two_way_dpi(pid)
            && let Some(Preference::Choice(mode)) = profiles
                .preferences
                .get(&name)
                .and_then(|s| s.get(&sensitivity::mode_key()))
            && matches!(mode.as_str(), "Basic" | "Advanced")
        {
            saved_options
                .get_or_insert_with(StageOptions::default)
                .basic = Some(mode == "Basic");
        }
        let imported_off = profiles.preferences.get(&name).is_some_and(|s| {
            s.get(&preference_key(
                "Performance",
                "Sensitivity",
                "Sensitivity Stages",
            )) == Some(&Preference::Toggle(false))
        });
        let views = crate::catalog::camera::Views::get(pid, profiles.preferences.get(&name));
        let curves = crate::catalog::dsp::Presets::get(pid, profiles.preferences.get(&name));
        let mut settings = editor_settings(profiles, p);
        if crate::catalog::camera::known(pid) {
            let pic = if self.hardware.readings.is_empty() {
                crate::catalog::camera::Picture::draft(pid).map(Value::Picture)
            } else {
                self.hardware.readings.iter().find_map(|(_, r, _)| {
                    r.as_ref()
                        .ok()
                        .copied()
                        .filter(|v| matches!(v, Value::Picture(_)))
                })
            };
            camera::merge(pid, &mut settings, pic);
            let current = if self.hardware.readings.is_empty() {
                crate::catalog::camera::Framing::draft(pid)
            } else {
                self.hardware.readings.iter().find_map(|(_, value, _)| {
                    if let Ok(Value::Framing(v)) = value {
                        Some(*v)
                    } else {
                        None
                    }
                })
            };
            if let Some(v) = current.and_then(|base| views.active(base)) {
                settings.insert(
                    crate::catalog::camera::Property::View.label().into(),
                    Value::Framing(v),
                );
            }
        }
        let prefer_saved =
            preview || (self.product.opened(pid) && self.product.preview && filter.is_some());
        self.hardware
            .display_profile(pid, &name, prefer_saved, &settings);
        if filter.is_none() && !self.keyboard_mode_ready(ui, p, false) {
            return;
        }
        let rate_limit = self.hardware.rate_limit(pid);
        let polling_receiver = self.hardware.radios.get(&pid).copied();
        let shared_dock = self.hardware.shared_dock;
        let editor_options = EditorOptions {
            tracking_modes: preferences,
            rate_limit,
            views,
            curves,
            header: None,
        };
        let fly_separate = filter.is_some_and(|(_, group)| group == "Sensitivity")
            && self.fly_stage_row_available(p);
        let show_single =
            !fly_separate && (filter.is_none() || !self.hardware.integrated_stages(pid, &settings));
        // Stage zero is a UI label for the independent live DPI, never a
        // hardware stage index or an entry in the saved stage table.
        let independent_dpi = filter.is_some_and(|(_, group)| group == "Sensitivity")
            && show_single
            && self.hardware.readings.iter().any(|(c, result, next)| {
                matches!(c, Control::Stages { .. })
                    && matches!(result, Ok(Value::Stages { .. }))
                    && matches!(next, Some(Value::Stages { .. }))
            })
            && self.hardware.readings.iter().any(|(c, result, next)| {
                matches!(c, Control::Dpi { .. })
                    && matches!(result, Ok(Value::Dpi(..)))
                    && matches!(next, Some(Value::Dpi(..)))
            });
        let mut dependencies = DependentControls::default();
        let mut save = None;
        let mut sensor_edit = false;
        if filter.is_some()
            && self.hardware.reading == Some(pid)
            && self.hardware.readings.is_empty()
        {
            loading_row(ui, tr("Reading device settings…"));
            return;
        }
        if filter.is_some_and(|(_, group)| group == "Polling Rate")
            && !self
                .hardware
                .readings
                .iter()
                .any(|(c, _, _)| c.polling_control())
            && online
            && !preview
        {
            caption(ui, tr("Read this device's polling rate first"));
            if primary(ui, tr("Read controls"), self.pending.is_none()) {
                self.send(Job::Inspect(pid));
            }
            return;
        }
        if let Some((tab, group)) = filter
            && self.hardware.readings.is_empty()
        {
            for (i, c) in p.controls.iter().enumerate().filter(|(_, c)| {
                subset.is_none_or(|controls| controls.contains(*c))
                    && c.tab_for(pid) == tab
                    && control_group(**c) == group
                    && !(local_dim && **c == Control::SmartDimming)
                    && !camera::covers(pid, **c)
                    && (show_single || !matches!(c, Control::Dpi { .. }))
            }) {
                ui.push_id((pid, &name, "draft", i), |ui| {
                    if self.hardware.lighting_paused(pid) && c.device_lighting() {
                        caption(ui, trf!("{0} · Manage device lighting is off in Settings.", tr(c.label())));
                        return;
                    }
                    if c.label() == "Polling" && !performance_card {
                        ui.label(tr("The frequency (Hz) of data updates in a second."));
                    }
                    let show_name = header.is_none_or(|(owner, _)| owner != *c)
                        && c.label() != "Polling"
                        && !group.eq_ignore_ascii_case(c.label())
                        && !(group == "LED Indicator" && matches!(c, Control::Indicator(_)));
                    let initial = match *c {
                        Control::Camera(crate::catalog::camera::Property::Picture) => crate::catalog::camera::Picture::draft(pid).map(Value::Picture),
                        Control::Camera(prop) => settings
                            .get(&setting_key(*c))
                            .copied()
                            .filter(|v| compatible(pid, *v, *v, *c))
                            .or_else(|| prop.draft(pid)),
                        Control::Stages { .. } if crate::catalog::can_resize_stages(pid) => {
                            let mut dpi = [[0; 2]; 5];
                            dpi[0] = match self.hardware.drafts.get("DPI").or_else(|| settings.get("DPI")) {
                                Some(Value::Dpi(x, y)) => [*x, *y],
                                _ => [800; 2],
                            };
                            Some(Value::Stages { active: 1, count: 1, dpi })
                        }
                        _ => starting_value(pid, *c),
                    };
                    if let Some(example) = initial {
                        let key = setting_key(*c);
                        let saved = settings.get(&key).copied();
                        let unavailable = unavailable_rate(pid, *c, saved, rate_limit);
                        // An offline profile can legitimately have been saved
                        // through a faster receiver. Don't preselect 1 kHz.
                        let stored = saved.filter(|v| unavailable.is_some() || compatible(pid, *v, example, *c));
                        let draft = self.hardware.drafts.entry(key.clone()).or_insert(stored.unwrap_or(example));
                        self.hardware.draft_seeds.entry(key.clone()).or_insert(*draft);
                        let mut options = saved_options.clone().unwrap_or_default();
                        if saved_options.is_none()
                            && imported_off
                            && stored.is_none()
                            && let Some(Value::Dpi(x, y)) = selected_dpi(*draft)
                        {
                            options.disabled.push([x, y]);
                        }
                        if wheel_card && matches!(c, Control::SmartReel) {
                            ui.separator();
                        }
                        let choice = profile_menu(ui, pid, *c, *draft, stored, None, (show_name, false));
                        if choice == Choice::Load
                            && let Some(value) = stored
                        {
                            *draft = value;
                        }
                        let before = *draft;
                        if let Some((prior_value, prior_options)) = &self.hardware.stage_draft
                            && *prior_value == before
                        {
                            options.clone_from(prior_options);
                        }
                        let old_options = options.clone();
                        dependencies.gate(ui, *c, *draft);
                        if let Value::Oled(crate::catalog::oled::Setting::Active, n) = draft
                            && filter.is_some()
                        {
                            self.product.oled.select(ui, pid, n, header.filter(|(owner, _)| *owner == *c).map(|(_, slot)| slot));
                        } else if !wheel_card || !wheel_editor(ui, *c, draft) {
                            value_editor(ui, pid, *c, draft, &mut options, editor_options.for_control(*c, header));
                        }
                        if !power_card && matches!(c, Control::Threshold(_) | Control::BluetoothThreshold) {
                            caption(ui, threshold_status(pid, None, stored));
                        }
                        if let Some(hz) = unavailable {
                            caption(ui, trf!("Saved in this profile · {0} Hz. Connect a compatible receiver to use this rate.", hz));
                        }
                        if has_stage_options(pid, *draft) {
                            self.hardware.stage_draft = Some((*draft, options.clone()));
                        }
                        let metadata = options_changed(ui, &old_options, &options);
                        if finished_edit(ui, ui.id().with("local"), Some(before), Some(*draft)) || metadata || choice == Choice::Save {
                            save = Some((key, *draft, options));
                        }
                        ui.add_space(if wheel_card || power_card { 2. } else { 6. });
                    } else {
                        if show_name {
                            ui.label(tr(control_title(pid, *c)));
                        }
                        if let Some(saved) = settings.get(&setting_key(*c)) {
                            caption(ui, trf!("Saved · {0}", reading(pid, *c, *saved)));
                        }
                        caption(
                            ui,
                            match c {
                                Control::Gamepad(s) if s.switches_usb() => {
                                    tr("Connect the controller to change modes. To leave Xbox mode, press Function + Menu + A for XInput or Function + Menu + Y for HID.")
                                }
                                Control::Ports => tr("Read the controller to see connected strips and their LED counts."),
                                Control::Pump | Control::Radiator => tr("Read the cooler to check temperatures and fan speed."),
                                Control::Fan(_) | Control::SystemFans => tr("Read the controller to see measured RPM."),
                                Control::PerformanceMode => tr("Connect power and read the system to change its performance mode and fan controls."),
                                Control::Battery(_) | Control::EarbudLevels => tr("Connect the device to read the charge level."),
                                Control::Laptop(f) => tr(f.hint()),
                                Control::Timer(crate::catalog::timers::Field::GlobalDim, _) => tr("Connect the device to change idle dimming across all profiles."),
                                Control::System(crate::catalog::system::Field::AutoPair) => {
                                    tr("Connect the receiver to change automatic pairing. This setting applies across profiles.")
                                }
                                Control::System(crate::catalog::system::Field::Charge) => {
                                    tr("Connect the device to change the charging limit. It applies across profiles.")
                                }
                                Control::Listening(crate::catalog::listening::Field::BluetoothSwitch | crate::catalog::listening::Field::NommoSource) => {
                                    tr("Connect the device to switch its active input.")
                                }
                                Control::Listening(crate::catalog::listening::Field::Source) => {
                                    tr("Connect the speakers to select USB, AUX or Bluetooth. This choice stays out of profiles.")
                                }
                                Control::Stages { .. } | Control::BluetoothStages { .. } => tr("Read the device to edit its current DPI stages."),
                                #[cfg(not(target_os = "macos"))]
                                Control::BoardLeds => tr("Read the mainboard to check configured LED counts."),
                                #[cfg(not(target_os = "macos"))]
                                Control::BoardColor(_) => tr("Read the mainboard. Only independent ARGB headers already set to Static can change color."),
                                Control::StreamFirmware | Control::StreamBrightness => {
                                    tr("Close Loupedeck and read the controller to check the firmware and set brightness.")
                                }
                                Control::PodBattery | Control::BluetoothBattery | Control::BluetoothLight | Control::BluetoothEffect { .. } | Control::BluetoothMouseSleep | Control::BluetoothThreshold | Control::BluetoothSleep | Control::BluetoothEq(_) => {
                                    tr("Scan paired Bluetooth devices and read the current settings.")
                                }
                                Control::Sound(_) | Control::MicMute | Control::MicrophoneMute | Control::MicrophoneVolume | Control::Camera(_) => {
                                    tr("Read the device to check which settings are available.")
                                }
                                _ => tr("Read the device to discover its active zones and supported effects."),
                            },
                        );
                    }
                });
            }
        }
        let ready = online
            && self.hardware.selected == Some(pid)
            && self.pending.is_none()
            && self.confirmation.is_none();
        let dimming_ready = self.hardware.smart_dimming_arrival(pid).is_some();
        let active_polling = self.active_rate(pid);
        let owns_rule = active_polling.is_none_or(|s| self.editing_rate_owner(s));
        let shown_rule = active_polling.map(|s| self.shown_rule(s));
        let shown_rates = self
            .hardware
            .readings
            .iter()
            .filter_map(|(c, old, _)| {
                if let Ok(Value::Polling(hz)) = old {
                    Some((*c, self.shown_manual_rate(pid, *c, *hz)))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let mut revise_polling = None;
        let mut manual_polling = None;
        let threshold_warning = if online && !preview {
            power::threshold_polling(
                pid,
                polling_receiver.map(|rx| (rx, rx == crate::model::DOCK && shared_dock)),
                self.hardware
                    .readings
                    .iter()
                    .filter_map(|(c, result, _)| result.as_ref().ok().map(|v| (*c, v))),
            )
            .err()
        } else {
            None
        };
        let mut write = None;
        let keyboard_backlight = crate::catalog::quick_lighting::single_backlight(
            pid,
            self.hardware.readings.iter().map(|(c, _, _)| *c),
        );
        // The 35K exposes stored logo/wheel levels as well as live LED
        // controls. Show only the live versions in the current Lighting
        // page when both readings are available; keep profile and diagnostic
        // editors intact, and never substitute live values for stored ones.
        let hide_stored_basilisk = subset.is_none()
            && matches!(pid, 0x00cc | 0x00cd)
            && filter == Some(("Lighting", "Brightness"))
            && online
            && !prefer_saved
            && !self.hardware.pending_read(pid)
            && [1, 4, 10].into_iter().all(|zone| {
                self.hardware.readings.iter().any(|(c, result, _)| {
                    *c == (Control::Zone { tx: 0x1f, zone })
                        && matches!(result, Ok(Value::Brightness(_)))
                })
            });
        let hide_stored_argb = subset.is_none()
            && pid == crate::catalog::strips::USB
            && filter == Some(("Lighting", "Brightness"))
            && online
            && !prefer_saved
            && !self.hardware.pending_read(pid)
            && complete_argb_live_brightness(pid, &self.hardware.readings);
        let lighting_blocked = self.hardware.lighting_paused(pid);
        for (i, (c, result, next)) in self.hardware.readings.iter_mut().enumerate() {
            if subset.is_some_and(|controls| !controls.contains(c))
                || keyboard_effect.is_some_and(|only| only != *c)
            {
                continue;
            }
            if hide_stored_basilisk
                && matches!(
                    c,
                    Control::Brightness {
                        tx: 0x1f,
                        extended: true,
                        zone: 1 | 4
                    }
                )
            {
                continue;
            }
            if hide_stored_argb
                && matches!(
                    c,
                    Control::Brightness {
                        tx: 0x3f,
                        extended: true,
                        zone: 26..=31
                    }
                )
            {
                continue;
            }
            if keyboard_backlight.is_some() && matches!(c, Control::Zone { zone: 5, .. }) {
                continue;
            }
            if local_dim && *c == Control::SmartDimming && result.is_ok() {
                continue;
            }
            if !show_single && matches!(c, Control::Dpi { .. }) {
                continue;
            }
            if filter.is_some()
                && crate::catalog::system::dual_power(pid)
                && *c == Control::BladeBrightness
            {
                continue;
            }
            if filter
                .is_some_and(|(tab, group)| tab != c.tab_for(pid) || group != control_group(*c))
            {
                continue;
            }
            ui.push_id((pid, &name, prefer_saved, i), |ui| {
                if lighting_blocked && c.device_lighting() {
                    caption(ui, trf!("{0} · Manage device lighting is off in Settings.", tr(c.label())));
                    return;
                }
                let show_name = header.is_none_or(|(owner, _)| owner != *c) && filter.is_none_or(|(_, group)| {
                    !(group == "Polling Rate" && c.label() == "Polling"
                        || group.eq_ignore_ascii_case(control_title(pid, *c)))
                });
                if wheel_card {
                    if matches!(c, Control::SmartReel) {
                        ui.separator();
                    }
                } else if show_name
                    && !matches!(c, Control::Processor(_) | Control::GameMode { .. } | Control::BladeGame)
                    && !(performance_card || power_card || c.polling_control())
                {
                    ui.separator();
                }
                if power_card && matches!(c, Control::Timer(crate::catalog::timers::Field::DimTime(_) | crate::catalog::timers::Field::SleepTime(_), _)) {
                    ui.add_space(2.);
                }
                let menu = filter.is_some()
                    && !c.live_only_for(pid)
                    && !c.read_only()
                    && !matches!(*c, Control::MicEq | Control::PlaybackEq | Control::BluetoothEq(_))
                    && result.is_ok()
                    && next.is_some()
                    && !matches!(next, Some(Value::StreamLevel(_)));
                if !(menu || !show_name
                    || matches!(next, Some(Value::Toggle(_)) if idle_power_toggle(pid, *c))
                    || power_card && compact_idle_duration(pid, *c) && result.is_ok() && next.is_some()) {
                    overline(ui, tr(if hide_stored_argb {
                        match *c {
                            Control::Zone { tx: 0x3f, zone: zone @ 26..=31 } => {
                                Control::Brightness { tx: 0x3f, extended: true, zone }.label()
                            }
                            _ => control_title(pid, *c),
                        }
                    } else {
                        control_title(pid, *c)
                    }));
                }
                let (Ok(old), Some(edit)) = (result.as_ref(), next.as_mut()) else {
                    if let Some(saved) = settings.get(&setting_key(*c)) {
                        caption(ui, trf!("Saved · {0}", reading(pid, *c, *saved)));
                    }
                    if let Err(e) = result {
                        caption(ui, notice(e));
                    }
                    return;
                };
                if let Value::StreamLevel(level) = edit {
                    caption(
                        ui,
                        tr("Choose a screen brightness. The controller can acknowledge the command, but cannot report its current brightness."),
                    );
                    ui.horizontal_wrapped(|ui| {
                        for n in 1..=10 {
                            ui.selectable_value(level, Some(n), n.to_string());
                        }
                    });
                    if primary(ui, tr("Set screen brightness"), ready && level.is_some()) {
                        self.confirmation = Some(Job::Change(Change {
                            pid,
                            control: *c,
                            previous: *old,
                            next: *edit,
                        }));
                    }
                    return;
                }
                if let Value::ReceiverQuality(q) = *old {
                    let tint = match q {
                        1 => Color32::RED,
                        2 => Color32::from_rgb(255, 127, 0),
                        3 => Color32::YELLOW,
                        _ => Color32::GREEN,
                    };
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(14., 14.), Sense::hover());
                        ui.painter().circle_filled(r.center(), 6., tint);
                        ui.label(control_value(*old));
                    });
                    return;
                }
                if !menu && !matches!(c, Control::Threshold(_) | Control::BluetoothThreshold) {
                    let value = match (*c, *old) {
                        (Control::Pump, Value::Pump(temp, rpm)) => {
                            let coolant = super::cooler::temperature(temp, super::cooler::fahrenheit(ui));
                            format!("{rpm} RPM · {} {coolant}", tr("Coolant temperature"))
                        }
                        (Control::Radiator, Value::FanSpeed(rpm)) => format!("{} · {rpm} RPM", tr("Measured")),
                        _ => reading(pid, *c, *old),
                    };
                    caption(ui, trf!("On device · {0}", value));
                }
                if matches!(*c, Control::MicEq | Control::PlaybackEq | Control::BluetoothEq(_)) {
                    caption(ui, trf!("Edit the equalizer from {0}.", tr(c.tab_for(pid))));
                    return;
                }
                if c.read_only() {
                    if matches!(c, Control::BluetoothStages { .. }) {
                        caption(ui,tr("Read only. Editing requires profile 1 to be active and all five DPI stages to be verified."));
                    }
                    return;
                }
                if !polling_preview && c.polling_control() && let Value::Polling(old_hz) = *old {
                    let available = owns_rule && ready && !polling_pending && c.rates_for(pid).iter().any(|&hz| hz <= rate_limit)
                        && active_polling.is_none_or(|s| s.rate.is_some() && c.switchable_polling(pid));
                    let key = setting_key(*c);
                    let saved = settings.get(&key).copied();
                    let unavailable = unavailable_rate(pid, *c, saved, rate_limit);
                    let stored = saved.filter(|v| unavailable.is_none() && compatible(pid, *v, *old, *c));
                    // A full-screen override is never a profile's desktop
                    // value. Load remains a local preview until the user
                    // explicitly writes it or selects a rate.
                    let desktop = active_polling.map_or(old_hz, |s| s.rule.desktop);
                    let selected = shown_rule.map(|r| r.desktop).unwrap_or_else(|| {
                        shown_rates.iter().find(|(control, _)| *control == *c).map_or(old_hz, |(_, hz)| *hz)
                    });
                    let preview_id = ui.id().with(("preview-rate", desktop, active_polling.map(|s| s.slot)));
                    let mut loaded = ui.data(|d| d.get_temp::<u16>(preview_id))
                        .filter(|&hz| stored == Some(Value::Polling(hz)) && hz != desktop);
                    let mut clicked = None;
                    ui.add_enabled_ui(available, |ui| {
                        if menu {
                            let value = Value::Polling(loaded.unwrap_or(selected));
                            match profile_menu(ui, pid, *c, value, stored, Some(Value::Polling(desktop)), (show_name, false)) {
                                Choice::Load => if let Some(Value::Polling(hz)) = stored { loaded = Some(hz); },
                                Choice::Device => loaded = None,
                                Choice::Save if available => save = Some((key, value, StageOptions::default())),
                                _ => {}
                            }
                        }
                        clicked = rate_choices(ui, c.rates_for(pid), rate_limit, Some(loaded.unwrap_or(selected)));
                        if let Some(hz) = loaded {
                            caption(ui, trf!("Desktop rate · {0} Hz", desktop));
                            ui.horizontal_wrapped(|ui| {
                                if command(ui, tr("Write preview to device")).clicked() {
                                    clicked = Some(hz);
                                }
                                if small(ui, tr("Revert")).clicked() { loaded = None; }
                            });
                        } else if desktop > rate_limit || !c.rates_for(pid).contains(&desktop) {
                            caption(ui, trf!("On device · {0}", reading(pid, *c, Value::Polling(desktop))));
                        }
                    });
                    if let Some(hz) = unavailable {
                        caption(ui, trf!("Saved in this profile · {0} Hz. Unavailable on this connection.", hz));
                    } else if let Some(Value::Polling(hz)) = stored
                        && hz != desktop && loaded.is_none() && selected == desktop
                    {
                        let label = if active_polling.is_some() {
                            trf!("Desktop rate · {0} Hz", desktop)
                        } else {
                            trf!("On device · {0}", reading(pid, *c, Value::Polling(desktop)))
                        };
                        caption(ui, label);
                        caption(ui, trf!("Saved in this profile · {0} Hz", hz));
                        if ui.add_enabled(available, Button::new(trf!("Apply saved {0}", reading(pid, *c, Value::Polling(hz))))).clicked() {
                            clicked = Some(hz);
                        }
                    }
                    if let Some(hz) = clicked.filter(|_| available) {
                        loaded = None;
                        if let (Some(status), Some(rule)) = (active_polling, shown_rule) {
                            revise_polling = Some((*c, status, crate::catalog::polling::Rule { desktop: hz, ..rule }));
                        } else {
                            manual_polling = Some((*c, old_hz, hz));
                        }
                    }
                    ui.data_mut(|d| {
                        if let Some(hz) = loaded {
                            d.insert_temp(preview_id, hz);
                        } else {
                            d.remove::<u16>(preview_id);
                        }
                    });
                    if c.rates_for(pid).iter().any(|hz| *hz > rate_limit) {
                        caption(ui, trf!("Up to {0} Hz on this connection.", rate_limit));
                    }
                    if let Some(note) = crate::catalog::polling::mouse_hint(pid, polling_receiver, shared_dock, *c) {
                        let prefix = c.saved_polling().filter(|saved| Some(*saved) == header_saved)
                            .map(|(slot, hz)| format!("Slot {slot} saved rate {hz} Hz."));
                        let remaining = prefix.as_deref().and_then(|prefix| note.strip_prefix(prefix))
                            .unwrap_or(&note).trim();
                        if !remaining.is_empty() {
                            caption(ui, notice(remaining));
                        }
                    }
                    return;
                }
                let ready = if matches!(c, Control::Threshold(_) | Control::BluetoothThreshold) && let Some(warning) = threshold_warning {
                    caption(ui, notice(warning));
                    false
                } else if *c == Control::SmartDimming && !preview && !dimming_ready {
                    caption(ui, tr("Could not verify the lighting controller. Refresh the device."));
                    false
                } else {
                    ready
                };
                if !ready {
                    // The worker consumes the current reading and supplies a
                    // fresh one after each write. Don't lose edits in flight.
                    ui.disable();
                }
                let key = setting_key(*c);
                let saved = settings.get(&key).copied();
                let unavailable = unavailable_rate(pid, *c, saved, rate_limit);
                let stored = saved.filter(|v| unavailable.is_none() && compatible(pid, *v, *old, *c));
                if let (Some(Value::Dynamic(saved)), Value::Dynamic(live)) = (stored, &mut *edit)
                    && *old == Value::Dynamic(*live)
                    && live.matches(saved)
                    && live.enabled
                {
                    live.custom = saved.custom;
                }
                let choice = if menu {
                    profile_menu(ui, pid, *c, *edit, stored, Some(*old), (show_name, independent_dpi && matches!(c, Control::Stages { .. })))
                } else {
                    Choice::Keep
                };
                if independent_dpi && matches!(c, Control::Dpi { .. }) {
                    ui.label(RichText::new(tr("DPI 0 · Live sensitivity")).color(INK));
                }
                match choice {
                    Choice::Load => {
                        if let Some(v) = stored {
                            *edit = v;
                        }
                    }
                    Choice::Device => *edit = *old,
                    _ => {}
                }
                // A valid saved rate can exceed this connection's current
                // choices. Keep the reading visible with no button selected.
                let unlisted_rate = matches!(*old, Value::Polling(hz)
                    if hz > rate_limit || !c.rates_for(pid).contains(&hz));
                let rate_differs = matches!(old, Value::Polling(_)) && stored.is_some_and(|v| v != *old);
                if !wheel_card && menu && (*old != *edit || unlisted_rate || rate_differs) && !matches!(c, Control::Threshold(_) | Control::BluetoothThreshold) {
                    caption(ui, trf!("On device · {0}", reading(pid, *c, *old)));
                }
                let mut options = if stored == Some(*edit) || crate::catalog::local_stages(pid) && matches!(edit, Value::Dpi(..)) {
                    saved_options.clone().unwrap_or_default()
                } else {
                    StageOptions::default()
                };
                // Loading a local value is a preview. Only a change made
                // inside the live editor can start an automatic write.
                let before = *edit;
                if let Some((prior_value, prior_options)) = &self.hardware.stage_draft
                    && *prior_value == before
                {
                    options.clone_from(prior_options);
                }
                let old_options = options.clone();
                dependencies.gate(ui, *c, *edit);
                let mut rate_click = false;
                if let Value::Polling(hz) = edit {
                    // A local profile may already highlight this rate even
                    // though the current connection still reports another.
                    rate_click = polling_editor(ui, pid, *c, hz, rate_limit)
                        && (c.saved_polling().is_some_and(|(_,saved)| saved != *hz)
                            || *old != *edit || stored != Some(*edit));
                } else if let Value::Oled(crate::catalog::oled::Setting::Active, n) = edit
                    && filter.is_some()
                {
                    self.product.oled.select(ui, pid, n, header.filter(|(owner, _)| *owner == *c).map(|(_, slot)| slot));
                } else if keyboard_effect == Some(*c)
                    && static_frame::supported(pid)
                    && let Control::Effect { mask, zone: 5, tx: 31 } = *c
                {
                    // Static also has a separately reviewed frame command.
                    // Keep the actual mask unchanged for every hardware edit.
                    super::preset::zone(ui, pid, mask | 2, edit);
                } else if !wheel_card || !menu || !wheel_editor(ui, *c, edit) {
                    value_editor(ui, pid, *c, edit, &mut options, editor_options.for_control(*c, header));
                }
                if wheel_card && menu && *old != *edit {
                    // Keep the wheel rail stationary throughout a live drag.
                    caption(ui, trf!("On device · {0}", reading(pid, *c, *old)));
                }
                if let Value::Threshold(level) = *old
                    && (!power_card || !menu) {
                    // Keep this below the slider so starting a drag cannot move the rail.
                    caption(ui, threshold_status(pid, Some(level), stored));
                }
                if let Some(hz) = unavailable {
                    caption(ui, trf!("Saved in this profile · {0} Hz. Unavailable on this connection.", hz));
                } else if let Some(Value::Polling(hz)) = stored
                    && Some(*old) != stored
                {
                    caption(ui, trf!("Saved in this profile · {0} Hz", hz));
                }
                if matches!(edit, Value::Polling(_))
                    && let Some(note) = crate::catalog::polling::mouse_hint(
                        pid, polling_receiver, shared_dock, *c,
                    )
                {
                    let prefix = c.saved_polling().filter(|saved| Some(*saved) == header_saved)
                        .map(|(slot, hz)| format!("Slot {slot} saved rate {hz} Hz."));
                    let remaining = prefix.as_deref().and_then(|prefix| note.strip_prefix(prefix))
                        .unwrap_or(&note).trim();
                    if !remaining.is_empty() {
                        caption(ui, notice(remaining));
                    }
                }
                if has_stage_options(pid, *edit) {
                    self.hardware.stage_draft = Some((*edit, options.clone()));
                }
                let can_save = savable(pid, *c, *edit);
                let committed = if *c == Control::SmartDimming {
                    // Both widgets are discrete clicks, not drag previews.
                    ready && ui.is_enabled() && before != *edit
                } else {
                    finished_edit(ui, ui.id().with("live"), Some(before), Some(*edit))
                        || (rate_click && ui.input(|i| i.focused))
                };
                let change = Change {
                    pid,
                    control: *c,
                    previous: *old,
                    next: *edit,
                };
                let differs = |v: Value| *old != v
                    && match (*old, v) {
                        (Value::Threshold(a), Value::Threshold(b)) => power::threshold_percent_for(pid, a) != power::threshold_percent_for(pid, b),
                        (Value::Dynamic(a), Value::Dynamic(b)) => !a.matches(b),
                        (Value::Picture(a), Value::Picture(b)) => !a.same(b),
                        (Value::Framing(a), Value::Framing(b)) => a.axes != b.axes,
                        (Value::Optics(a), Value::Optics(b)) => !a.same(b),
                        _ => true,
                    };
                let changed = can_save && (differs(*edit) || rate_click
                    && c.saved_polling().is_some_and(|(_,saved)| *edit != Value::Polling(saved)));
                let metadata = options_changed(ui, &old_options, &options);
                let commit = ready && can_save && (committed || metadata || choice == Choice::Save);
                let live_only = c.live_only_for(pid);
                // Keep the same profile for these controls on the device
                // page and in Devices & Modules.
                if !c.read_only() && !live_only && commit {
                    sensor_edit = committed && matches!(*c, Control::Dpi { .. } | Control::Stages { .. });
                    save = Some((key, *edit, options.clone()));
                }
                // The regular preset can echo the exact color while the
                // keyboard stays dark. Allow an explicit retry of that color.
                let keyboard_color = static_frame::keyboard_static(pid, *c, *edit);
                if !preview && ready && !changed && keyboard_color
                    && command(ui, tr("Send keyboard color…")).clicked()
                {
                    write = Some(change);
                }
                let immediate =
                    !preview && ready && changed && committed && !matches!(*c, Control::Tracking | Control::SurfaceTracking | Control::Cooler(_) | Control::Ports);
                if immediate {
                    write = Some(change);
                }
                if !preview && ready && !commit && *old == *edit && power_or_polling(*c)
                    && let Some(value) = stored.filter(|v| differs(*v))
                    && command(ui, trf!("Apply saved {0}", reading(pid, *c, value))).clicked()
                {
                    write = Some(Change { next: value, ..change });
                }
                if !preview
                    && ready
                    && changed
                    && !immediate
                    && (stored == Some(*edit)
                        || matches!(
                            *c,
                            Control::Tracking | Control::SurfaceTracking | Control::PerformanceMode | Control::Cooler(_) | Control::Ports
                        )
                        || matches!(*c, Control::Camera(_))
                        || matches!(old, Value::Effect(8, _)))
                {
                    ui.horizontal_wrapped(|ui| {
                        if command(
                            ui,
                            if matches!(c, Control::Cooler(_)) {
                                tr("Review cooling change")
                            } else if matches!(c, Control::Ports) {
                                tr("Review LED counts")
                            } else {
                                tr("Write preview to device")
                            },
                        )
                        .clicked()
                        {
                            write = Some(change);
                        }
                        if small(ui, tr("Revert")).clicked() {
                            *edit = *old;
                        }
                    });
                }
            });
        }
        if let Some((c, status, rule)) = revise_polling {
            self.queue_active_rate(c, status, rule, true);
            ui.ctx().request_repaint_after(Duration::from_millis(300));
            return;
        }
        if let Some((c, old, next)) = manual_polling {
            self.queue_manual_rate(pid, c, old, next);
            ui.ctx().request_repaint_after(Duration::from_millis(300));
            return;
        }
        let mut revision = None;
        if let Some((key, v, options)) = save {
            let mut next = self.library.clone();
            let profiles = next.products.entry(p.model).or_default();
            save_setting(profiles, name, pid, key.clone(), v, options);
            if sensor_edit {
                revision = self.active_revision(p, &next, None);
            }
            // A local conflict must not leave the device ahead of the
            // displayed profile. Only the field that completed is committed.
            if next != self.library && !self.update_library(next) {
                return;
            }
            if let Some(seed) = self.hardware.draft_seeds.get_mut(&key) {
                *seed = v;
            }
            if write.is_none() {
                if preview && let Some(update) = revision.take() {
                    // A selected local profile owns the live DPI only. Keep
                    // the stage table on the underlying device intact.
                    self.send(Job::LiveButtons(crate::catalog::buttons::live::Request {
                        plan: update.plan,
                        focus: None,
                    }));
                    return;
                }
                self.saved_locally(pid, false);
                self.hardware.message = "Saved locally. Device unchanged.".into();
            }
        }
        if let Some(change) = write {
            if static_frame::keyboard_static(pid, change.control, change.next) {
                self.review_keyboard_color(change);
                return;
            }
            if crate::catalog::freyja::supported(pid)
                && (matches!(change.next, Value::Haptics { enabled: false, .. })
                    || ((self.freyja.game_active() || self.freyja.impact_active().is_some())
                        && matches!(change.control, Control::Haptics | Control::HapticZone(_))))
            {
                self.freyja.stop();
            }
            if matches!(
                change.control,
                Control::Tracking
                    | Control::SurfaceTracking
                    | Control::PerformanceMode
                    | Control::Laptop(_)
                    | Control::Cooler(_)
                    | Control::Ports
            ) || matches!(change.next, Value::UsbMode(_))
                || matches!(change.control,Control::Display(f) if f.interrupting())
                || matches!(change.previous, Value::Effect(8, _))
                || matches!(change.next,Value::Dynamic(v) if v.enabled && v.mode==3)
            {
                self.confirmation = Some(Job::Change(change));
            } else {
                self.send(Job::Change(change));
                if self.pending.is_some() {
                    self.resume.revision = revision;
                }
            }
        }
        if crate::catalog::freyja::supported(pid)
            && filter.is_none_or(|(_, group)| group == control_group(Control::Haptics))
        {
            self.freyja_controls(ui, pid, ready && !preview && self.pending.is_none());
        }
    }

    fn freyja_controls(&mut self, ui: &mut Ui, pid: u16, ready: bool) {
        use crate::catalog::freyja::Zone;

        ui.add_space(12.);
        if self.freyja.game_active() {
            let feed = self.worker.chroma.get();
            if self.game_haptics.live(ui, feed) {
                self.freyja.stop();
                self.hardware.message = "Game haptics stopped.".into();
            }
            return;
        }
        if let Some(target) = self.freyja.impact_active() {
            self.live_impacts(ui, target);
            return;
        }
        if self.freyja.active() {
            caption(
                ui,
                tr(
                    "Listening to the default audio output for bass hits. Hiding the window stops playback.",
                ),
            );
            if command(ui, tr("Stop audio pulses")).clicked() {
                self.freyja.stop();
                self.hardware.message = "Audio pulses stopped.".into();
            }
            return;
        }
        let seat = self.hardware.seat_arrival(pid);
        let enabled = seat.is_some()
            && self
                .hardware
                .readings
                .iter()
                .any(|(_, value, _)| matches!(value, Ok(Value::Haptics { enabled: true, .. })));
        if !enabled {
            caption(
                ui,
                tr("Connect via USB and enable haptic intensity to test the zones."),
            );
        }
        if let Some(unit) = seat {
            let feed = self.worker.chroma.get();
            let request = ui
                .collapsing(tr("Game haptics"), |ui| {
                    self.game_haptics
                        .show(ui, unit, feed, ready && enabled, &mut self.freyja)
                })
                .body_returned
                .flatten();
            if let Some(request) = request {
                self.send(Job::Freyja(request));
                return;
            }
            if crate::meter::AVAILABLE
                && ui
                    .collapsing(tr("Impact pulses"), |ui| {
                        self.impact_options(ui, unit, ready)
                    })
                    .body_returned
                    == Some(true)
            {
                return;
            }
        }
        ui.add_enabled_ui(ready && enabled, |ui| {
            ui.label(tr("Test one zone at the current intensity"));
            ui.add_enabled_ui(self.freyja.ready(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    for zone in Zone::ALL {
                        let muted = self.hardware.readings.iter().any(|(c, value, _)| {
                            *c == Control::HapticZone(zone) && matches!(value, Ok(Value::Monitor(0)))
                        });
                        let button = ui.add_enabled(!muted, Button::new(tr(zone.name())));
                        if muted {
                            button.on_disabled_hover_text(tr("Raise this region’s intensity to test it."));
                        } else if button.clicked() {
                            self.seat_request(pid, Some(zone));
                        }
                    }
                });
            });
            ui.add_space(12.);
            caption(ui, tr("Bass hits on your default audio output trigger short pulses across the four zones, one at a time. Audio stays local. Hiding the window stops playback."));
            if primary(ui, tr("Start audio pulses"), true) {
                self.seat_request(pid, None);
            }
        });
    }

    fn seat_request(&mut self, pid: u16, zone: Option<crate::catalog::freyja::Zone>) {
        match self.freyja.request(pid, zone) {
            Ok(request) => self.send(Job::Freyja(request)),
            Err(e) => self.hardware.message = e.to_string(),
        }
    }
}

// An X/Y link or hidden stage is editor metadata. Saving it must not
// synthesize a rate, DPI or stage write.
fn options_changed(ui: &Ui, before: &StageOptions, after: &StageOptions) -> bool {
    completed_edit(
        ui,
        ui.id().with("stage-options"),
        before.clone(),
        after.clone(),
    )
    .is_some()
}

fn has_stage_options(pid: u16, v: Value) -> bool {
    matches!(v, Value::Stages { .. })
        || crate::catalog::local_stages(pid) && matches!(v, Value::Dpi(..))
}

impl Browser {
    pub(super) fn mouse_rates(&self, pid: u16) -> &'static [u16] {
        let rates = route(pid).via(self.radios.get(&pid).copied()).rates;
        let limit = self.rate_limit(pid);
        &rates[..rates.partition_point(|n| *n <= limit)]
    }

    pub(super) fn rate_limit(&self, pid: u16) -> u16 {
        let live = self.readings.iter().find_map(|(control, value, _)| {
            (self.selected == Some(pid) && matches!(value, Ok(Value::Polling(_))))
                .then_some(*control)
        });
        crate::catalog::polling::control_limit(
            pid,
            self.radios.get(&pid).copied(),
            self.shared_dock,
            live,
        )
    }

    // The page has one sensitivity editor. The individual DPI control is
    // still useful if a reading failed or a temporary DPI overrides the table.
    fn integrated_stages(
        &self,
        pid: u16,
        settings: &std::collections::BTreeMap<String, Value>,
    ) -> bool {
        if !crate::catalog::can_resize_stages(pid) {
            return false;
        }
        let saved = settings.get("DPI stages").copied().and_then(selected_dpi);
        if let (Some(single), Some(active)) = (settings.get("DPI"), saved)
            && *single != active
        {
            return false;
        }
        if self.readings.is_empty() {
            return true;
        }
        let live = |table| {
            self.readings.iter().find_map(|(c, old, _)| {
                if matches!(
                    (c, table),
                    (Control::Stages { .. }, true) | (Control::Dpi { .. }, false)
                ) {
                    old.as_ref().ok().copied().and_then(selected_dpi)
                } else {
                    None
                }
            })
        };
        let Some(active) = live(true) else {
            return false;
        };
        live(false) == Some(active)
            && (saved.is_some() || settings.get("DPI").is_none_or(|v| *v == active))
    }
}

fn power_or_polling(c: Control) -> bool {
    c.polling_control()
        || matches!(
            c,
            Control::Threshold(_)
                | Control::BluetoothThreshold
                | Control::Sleep(_)
                | Control::BluetoothMouseSleep
                | Control::Polling(_)
                | Control::ProfilePolling(_)
                | Control::FastPolling { .. }
        )
}

fn save_setting(
    profiles: &mut crate::product::Profiles,
    name: String,
    pid: u16,
    key: String,
    v: Value,
    options: StageOptions,
) {
    // Firmware can report multiple raw bytes for the same percentage. Keep
    // the live byte for comparisons and store the exact slider value locally.
    let v = if let Value::Threshold(raw) = v {
        let Some(level) = profile_threshold(pid, raw) else {
            return;
        };
        Value::Threshold(level)
    } else {
        v
    };
    if let Value::Processor(crate::catalog::dsp::Setting::Eq(curve)) = v {
        let prefs = profiles.preferences.entry(name.clone()).or_default();
        let mut bank = crate::catalog::dsp::Presets::get(pid, Some(prefs));
        bank.insert(curve);
        bank.save(prefs);
    }
    if let Value::Framing(view) = v {
        crate::catalog::camera::Views::save(
            pid,
            profiles.preferences.entry(name.clone()).or_default(),
            view,
        );
    }
    if let Value::Tracking(active) = v
        && pid != 0x83
    {
        save_tracking(
            profiles.preferences.entry(name.clone()).or_default(),
            active,
        );
    }
    if has_stage_options(pid, v) {
        let mut options = options;
        if crate::catalog::two_way_dpi(pid)
            && let Some(basic) = options.basic.take()
        {
            profiles
                .preferences
                .entry(name.clone())
                .or_default()
                .insert(
                    sensitivity::mode_key(),
                    Preference::Choice(if basic { "Basic" } else { "Advanced" }.into()),
                );
        }
        profiles
            .stage_options
            .entry(name.clone())
            .or_default()
            .insert(pid, options);
    }
    let routes = profiles.settings.entry(name).or_default();
    if let Some(p) = PRODUCTS.get(&pid).filter(|p| shared_power(p, &key, v)) {
        for other in PRODUCTS
            .values()
            .filter(|q| q.pid != pid && q.model == p.model && shared_power(q, &key, v))
        {
            routes.entry(other.pid).or_default().insert(key.clone(), v);
        }
    }
    let fields = routes.entry(pid).or_default();
    // A full profile applies the table first, then the single DPI. Mirror a
    // changed selection so the older scalar cannot undo the user's choice.
    if matches!(v, Value::Stages { .. })
        && let Some(active) = selected_dpi(v)
    {
        let previous = fields.get(&key).copied().and_then(selected_dpi);
        if let Some(dpi) = fields.get_mut("DPI")
            && (previous != Some(active) || previous == Some(*dpi))
        {
            *dpi = active;
        }
    }
    if let Value::Framing(view) = v {
        for (p, d) in view.parts() {
            fields.insert(p.label().into(), p.value(d));
        }
        fields.remove(&key);
    } else if let Value::Picture(pic) = v {
        for (p, d) in pic.parts() {
            fields.insert(p.label().into(), p.value(d));
        }
        fields.remove(&key);
    } else {
        fields.insert(key, v);
    }
}

/// A drag can end on a frame where the value itself no longer changes.
/// Remember only this widget's uninterrupted gesture. A profile load, a
/// missing frame, or a device refresh must not become a deferred write.
type HeldEdit<T> = (u64, T, T);

fn held_preview<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &Ui,
    id: Id,
    baseline: &T,
) -> Option<T> {
    let frame = ui.ctx().cumulative_frame_nr();
    ui.data(|d| d.get_temp::<HeldEdit<T>>(id))
        .filter(|(last, start, _)| *last + 1 >= frame && start == baseline)
        .map(|(_, _, proposed)| proposed)
}

pub(super) fn finished_edit(ui: &Ui, id: Id, before: Option<Value>, after: Option<Value>) -> bool {
    completed_edit(ui, id, before, after).is_some()
}
/// Return the value at the beginning of a completed gesture. The caller can
/// then restrict persistence to fields changed by that gesture.
pub(super) fn completed_edit<T: Clone + Default + PartialEq + Send + Sync + 'static>(
    ui: &Ui,
    id: Id,
    before: T,
    after: T,
) -> Option<T> {
    let frame = ui.ctx().cumulative_frame_nr();
    let held = ui
        .data_mut(|d| d.remove_temp::<HeldEdit<T>>(id))
        .filter(|(last, _, prior)| *last + 1 >= frame && *prior == before);
    if !ui.is_enabled() {
        return None;
    }
    let (down, released, focused, keyboard) = ui.input(|i| {
        let key = i.events.iter().any(|e| {
            matches!(
                e,
                Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::Cut
            )
        });
        (
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.focused,
            key,
        )
    });
    if !focused {
        return None;
    }
    if down {
        if before != after || held.is_some() {
            let start = held.map_or(before, |(_, start, _)| start);
            ui.data_mut(|d| d.insert_temp(id, (frame, start, after)));
        }
        return None;
    }
    if let Some((_, start, _)) = held {
        return (released && after != start).then_some(start);
    }
    ((released || keyboard) && before != after).then_some(before)
}

pub(super) fn editor_settings(
    profiles: &crate::product::Profiles,
    p: &crate::catalog::Product,
) -> std::collections::BTreeMap<String, Value> {
    let routes = profiles.settings.get(&profiles.selected);
    let mut settings = routes
        .and_then(|s| s.get(&p.pid))
        .cloned()
        .unwrap_or_default();
    // Older versions saved a device-wide edit only on the open connection.
    // Fill gaps in this view without changing existing per-connection data.
    if p.family == "Mouse"
        && let Some(routes) = routes
    {
        for (&pid, values) in routes {
            let Some(other) = PRODUCTS
                .get(&pid)
                .filter(|q| q.pid != p.pid && q.model == p.model)
            else {
                continue;
            };
            for (key, &v) in values {
                if !settings.contains_key(key)
                    && shared_power(other, key, v)
                    && shared_power(p, key, v)
                {
                    settings.insert(key.clone(), v);
                }
            }
        }
    }
    migrate_editor_values(p.pid, &mut settings);
    if let Some(prefs) = profiles.preferences.get(&profiles.selected) {
        for (key, value) in p.profile_values(prefs) {
            settings.entry(key.into()).or_insert(value);
        }
    }
    settings
}

// Adapt the editor's copy only. Merely opening a profile cannot save or apply
// a setting. Prefer the current key when a profile contains both generations.
fn migrate_editor_values(pid: u16, settings: &mut std::collections::BTreeMap<String, Value>) {
    if crate::catalog::system::has_logo(pid)
        && let Some(Value::Toggle(active)) = settings.remove("Lid logo")
    {
        use crate::catalog::system::Logo;
        settings
            .entry("Logo Effect".into())
            .or_insert(Value::Logo(if active { Logo::Static } else { Logo::Off }));
    }
    if let Some(rate) = settings.remove("Saved polling (profile 1)") {
        settings.entry("Polling".to_owned()).or_insert(rate);
    }
    if let Some(Value::Threshold(raw)) = settings.get_mut("Low battery threshold")
        && let Some(new) = power::saved_threshold(pid, *raw)
    {
        *raw = new;
    }
}

// Ordinary edits already save on click or release. Keep explicit copy
// actions and diagnostics available without repeating a save button below
// every field, and handle loads before the gesture snapshot.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Keep,
    Save,
    Load,
    Device,
}
impl App {
    /// A live-only control has no draft profile. Cancel must return to
    /// the exact reading, even when the widget is a two-way toggle.
    pub(super) fn cancel_live_change(&mut self, c: Change) {
        if c.control.live_only_for(c.pid)
            && self.hardware.selected == Some(c.pid)
            && let Some((_, Ok(value), draft)) = self
                .hardware
                .readings
                .iter_mut()
                .find(|(key, _, _)| *key == c.control)
            && *value == c.previous
            && *draft == Some(c.next)
        {
            *draft = Some(*value);
        }
    }
}
fn unavailable_rate(pid: u16, c: Control, saved: Option<Value>, limit: u16) -> Option<u16> {
    let Some(Value::Polling(hz)) = saved else {
        return None;
    };
    let offered = c.rates_for(pid).contains(&hz);
    ((!offered && crate::catalog::polling::saved_rate(pid, hz)) || (offered && hz > limit))
        .then_some(hz)
}

fn profile_threshold(pid: u16, raw: u8) -> Option<u8> {
    if power::writable_threshold(pid, raw) {
        Some(raw)
    } else if !power::readable_threshold(pid, raw) {
        None
    } else {
        power::threshold_raw(pid, power::threshold_percent_for(pid, raw).into())
    }
}

fn savable(pid: u16, c: Control, v: Value) -> bool {
    use crate::catalog::camera::Property;
    !matches!(v, Value::Effect(8, _))
        && !matches!((c, v), (Control::Sleep(_) | Control::BluetoothMouseSleep, Value::Sleep(seconds)) if !power::valid_timeout(pid, seconds))
        && !matches!(v, Value::Threshold(raw) if profile_threshold(pid, raw).is_none())
        && !matches!((c,v),(Control::Camera(Property::Isp(f)),Value::Optics(d)) if f.coarse(d))
}
fn power_description(pid: u16, c: Control) -> Option<&'static str> {
    if c.tab_for(pid) != "Power" {
        return None;
    }
    match c {
        Control::Sleep(_) | Control::BluetoothMouseSleep if !power::short_timeouts(pid) => {
            Some(tr("Enter sleep mode if idle for (minutes)"))
        }
        Control::Threshold(_) if power::wheel_warning(pid) => {
            Some(tr("Flash the scroll wheel below this battery level (%)"))
        }
        Control::Threshold(_) | Control::BluetoothThreshold
            if power::threshold_grid(pid).is_some() =>
        {
            Some(tr(
                "When wireless, enter Low Power Mode if the battery level is below (%)",
            ))
        }
        _ => None,
    }
}

// Collect profile actions while rendering a card; dispatch through the same
// editor on the next frame so existing save/load/device handling stays intact.
#[derive(Clone)]
struct CardProfileEntry {
    id: Id,
    title: String,
    details: Vec<String>,
    actions: Vec<(&'static str, Choice)>,
    snapshot: (Value, Option<Value>, Option<Value>),
}
#[derive(Clone, Default)]
struct CardProfiles {
    entries: Vec<CardProfileEntry>,
    model_values: Vec<String>,
}
// Reserve only a compact header slot; the existing editor still owns the
// toggle, its enabled state, profile actions and completed-edit handling.
pub(in crate::ui) fn idle_power_heading(ui: &mut Ui, title: &str) {
    let header = CardHeaderSwitch::reserve(ui, title, None);
    if let Some(id) = ui.data(|d| d.get_temp::<Id>(card_scope())) {
        ui.data_mut(|d| d.insert_temp(id.with("idle-power-header"), header));
    }
}

fn idle_power_header_switch(ui: &mut Ui, on: &mut bool, label: &str) -> bool {
    let Some(id) = ui.data(|d| d.get_temp::<Id>(card_scope())) else {
        return false;
    };
    let Some(header) = ui.data_mut(|d| {
        let key = id.with("idle-power-header");
        let slot = d.get_temp::<CardHeaderSwitch>(key);
        d.remove::<CardHeaderSwitch>(key);
        slot
    }) else {
        return false;
    };
    header.show(ui, on, label);
    true
}

fn idle_power_switch(ui: &mut Ui, on: &mut bool, label: &str) {
    if !idle_power_header_switch(ui, on, label) {
        field_switch(ui, on, label);
    }
}

fn compact_idle_duration(pid: u16, c: Control) -> bool {
    idle_power_toggle(pid, c)
        && matches!(
            c,
            Control::Timer(
                crate::catalog::timers::Field::DimTime(_)
                    | crate::catalog::timers::Field::SleepTime(_),
                _
            ) | Control::SilenceTimeout
                | Control::Sleep(_)
                | Control::BluetoothMouseSleep
        )
}

fn card_scope() -> Id {
    Id::new("device-card-profile-scope")
}
pub(in crate::ui) fn begin_card_profiles(ui: &Ui, id: Id) {
    ui.data_mut(|d| {
        d.insert_temp(card_scope(), id);
        d.insert_temp(id, CardProfiles::default());
    });
}
pub(in crate::ui) fn card_model_values(ui: &Ui, values: Vec<String>) -> bool {
    ui.data_mut(|d| {
        let Some(id) = d.get_temp::<Id>(card_scope()) else {
            return false;
        };
        d.get_temp_mut_or_default::<CardProfiles>(id).model_values = values;
        true
    })
}
fn card_options(ui: &mut Ui, card: &CardProfiles) {
    for entry in &card.entries {
        ui.separator();
        overline(ui, &entry.title);
        for detail in &entry.details {
            caption(ui, detail.as_str());
        }
        for &(label, choice) in &entry.actions {
            if command(ui, label).clicked() {
                let frame = ui.ctx().cumulative_frame_nr();
                ui.data_mut(|d| d.insert_temp(entry.id, (choice, entry.snapshot, frame)));
                ui.ctx().request_repaint();
                ui.close();
            }
        }
    }
    if !card.model_values.is_empty() {
        ui.separator();
        overline(ui, tr("Saved model preferences"));
        caption(
            ui,
            tr("Shared across connections. Connection-specific settings take precedence."),
        );
        for value in &card.model_values {
            ui.label(value);
        }
    }
}

pub(in crate::ui) fn end_card_profiles(ui: &mut Ui, id: Id, at: Pos2, tip: &str) {
    let card = ui.data_mut(|d| {
        d.remove::<Id>(card_scope());
        d.remove::<CardHeaderSwitch>(id.with("idle-power-header"));
        d.remove_temp::<CardProfiles>(id).unwrap_or_default()
    });
    let has_help = !tip.is_empty();
    if card.entries.is_empty() && card.model_values.is_empty() {
        if has_help {
            help(ui, at, tip);
        }
        return;
    }
    if has_help {
        help(ui, at - vec2(24., 0.), tip);
    }
    let r = Rect::from_center_size(at, Vec2::splat(20.));
    let mut sub = child(ui, r, id.with("help"));
    sub.spacing_mut().button_padding = Vec2::ZERO;
    sub.spacing_mut().interact_size = Vec2::splat(20.);
    sub.visuals_mut().button_frame = false;
    let response = sub
        .menu_button(
            RichText::new("•••").color(Color32::TRANSPARENT).size(10.),
            |ui| {
                ui.set_min_width(186.);
                ui.set_max_width(312.);
                if has_help {
                    ui.label(tip);
                }
                // A combined card can include many controls. Keep actions at
                // the bottom reachable, even on a short display.
                ScrollArea::vertical()
                    .id_salt(id.with("profile-actions"))
                    .max_height(ui.ctx().content_rect().height() * 0.65)
                    .show(ui, |ui| {
                        card_options(ui, &card);
                    });
            },
        )
        .response;
    paint_card_icon(ui, response.rect.center(), response.hovered(), false);
    response.on_hover_text(tr("Open profile options and device values."));
}

fn profile_menu(
    ui: &mut Ui,
    pid: u16,
    c: Control,
    value: Value,
    stored: Option<Value>,
    live: Option<Value>,
    (show_name, omit_performance_description): (bool, bool),
) -> Choice {
    let mut action = Choice::Keep;
    // Switches already have a label. Anchor the menu beside the switch,
    // leaving the full width for any manual slider below it.
    use crate::catalog::camera::{Feature, Property};
    let compact_power_toggle = matches!(value, Value::Toggle(_)) && idle_power_toggle(pid, c);
    let switch = matches!((c,value),(Control::Camera(p),Value::Optics(d)) if
        d.auto.is_some() || p==Property::LowLight || matches!(p,Property::Isp(f) if f.toggle()||f==Feature::Compression));
    let dsp = matches!(c, Control::Processor(_));
    let gaming = matches!(c, Control::GameMode { .. } | Control::BladeGame);
    let wheel = control_group(c) == "Scroll Wheel" && c.tab_for(pid) == "Customize";
    let performance = PRODUCTS.get(&pid).is_some_and(|p| p.family == "Mouse")
        && c.tab_for(pid) == "Performance"
        && matches!(control_group(c), "Sensitivity" | "Polling Rate");
    let power_detail = power_description(pid, c);
    let tracking = c == Control::Tracking;
    let inline = (wheel || compact_power_toggle) && ui.available_width() >= 310.
        || (gaming
            || switch && ui.available_width() >= 310.
            || dsp && ui.available_width() >= 398.)
            && live.is_none_or(|v| v == value);
    if let Some(card_id) = ui.data(|d| d.get_temp::<Id>(card_scope())) {
        let id = ui.id().with((card_id, pid, setting_key(c), "card-action"));
        let mut details = Vec::new();
        if let Some(v) = live {
            details.push(trf!("On device · {0}", reading(pid, c, v)));
        }
        if let Some(v) = stored {
            details.push(trf!("Saved · {0}", reading(pid, c, v)));
        }
        if power_detail.is_some()
            && matches!(c, Control::Threshold(_) | Control::BluetoothThreshold)
        {
            details.push(threshold_status(
                pid,
                live.and_then(|v| match v {
                    Value::Threshold(n) => Some(n),
                    _ => None,
                }),
                stored,
            ));
        }
        if matches!(c, Control::Threshold(_) | Control::BluetoothThreshold)
            && !savable(pid, c, value)
        {
            details.push(tr("Choose a percentage on the slider to save it to the profile.").into());
        }
        let mut actions = Vec::new();
        if ui.is_enabled() {
            if savable(pid, c, value) {
                actions.push((tr("Save to profile"), Choice::Save));
            }
            if stored.is_some_and(|v| v != value) {
                actions.push((tr("Load saved value"), Choice::Load));
            }
            if live.is_some_and(|v| v != value) {
                actions.push((tr("Use device value"), Choice::Device));
            }
        }
        let snapshot = (value, stored, live);
        let frame = ui.ctx().cumulative_frame_nr();
        let choice = ui.data_mut(|d| {
            let pending = d.get_temp::<(Choice, (Value, Option<Value>, Option<Value>), u64)>(id);
            d.remove::<(Choice, (Value, Option<Value>, Option<Value>), u64)>(id);
            let pending = pending
                .filter(|(_, previous, queued)| {
                    *previous == snapshot && frame.saturating_sub(*queued) <= 1
                })
                .map_or(Choice::Keep, |(choice, _, _)| choice);
            let allowed = actions.iter().any(|(_, c)| *c == pending);
            let card = d.get_temp_mut_or_default::<CardProfiles>(card_id);
            card.entries.push(CardProfileEntry {
                id,
                title: tr(control_title(pid, c)).into(),
                details,
                actions,
                snapshot,
            });
            if allowed { pending } else { Choice::Keep }
        });
        if tracking {
            ui.label(tr("Choose the same lift-off distance for all surfaces."));
        } else if let Some(detail) = power_detail {
            ui.label(RichText::new(detail).color(INK));
        } else if performance && !omit_performance_description {
            ui.label(match c {
                Control::Dpi { .. } | Control::Stages { .. } => {
                    tr("The number of dots-per-inch (DPI) of mouse movement.")
                }
                _ => tr("The frequency (Hz) of data updates in a second."),
            });
        } else if show_name
            && !compact_idle_duration(pid, c)
            && !compact_power_toggle
            && !switch
            && !dsp
            && !gaming
            && !wheel
            && !matches!(c, Control::Oled(_))
        {
            if live.is_some() {
                overline(ui, tr(control_title(pid, c)));
            } else {
                ui.label(tr(control_title(pid, c)));
            }
        }
        return choice;
    }
    let numeric_row = !inline
        && matches!(
            value,
            Value::Monitor(_)
                | Value::MicrophoneVolume(_)
                | Value::MonitorLevel(_)
                | Value::Brightness(_)
                | Value::LimitedBrightness(_)
                | Value::Camera(_)
        );
    let mut options = |ui: &mut Ui| {
        if tracking {
            ui.label(tr("Choose the same lift-off distance for all surfaces."));
        } else if let Some(detail) = power_detail {
            ui.label(RichText::new(detail).color(INK));
        } else if performance && !omit_performance_description {
            let detail = match c {
                Control::Dpi { .. } => tr("The number of dots-per-inch (DPI) of mouse movement."),
                Control::Stages { .. } => {
                    tr("The number of dots-per-inch (DPI) of mouse movement.")
                }
                _ => tr("The frequency (Hz) of data updates in a second."),
            };
            ui.label(RichText::new(detail).color(INK));
        } else if show_name && !compact_power_toggle && !switch && !dsp && !gaming && !wheel {
            let label = tr(control_title(pid, c));
            if numeric_row && ui.available_width() >= 120. {
                // Reserve enough space for the options button before laying
                // out the title. Long translations wrap without pushing it
                // to a separate row; the slider below keeps its full width.
                let width = ui.available_width() - 46. - ui.spacing().item_spacing.x;
                ui.allocate_ui_with_layout(
                    vec2(width, 25.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_width(width);
                        let title = if live.is_some() {
                            RichText::new(label).size(14.).color(GREEN)
                        } else {
                            RichText::new(label)
                        };
                        ui.add(Label::new(title).wrap());
                    },
                );
            } else if live.is_some() {
                overline(ui, label);
            } else {
                ui.label(label);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.visuals_mut().button_frame = false;
            ui.menu_button(RichText::new("•••").size(13.), |ui| {
                ui.visuals_mut().button_frame = true;
                ui.set_min_width(186.);
                ui.set_max_width(312.);
                overline(ui, tr(control_title(pid, c)));
                if power_detail.is_some()
                    && matches!(c, Control::Threshold(_) | Control::BluetoothThreshold)
                {
                    caption(
                        ui,
                        threshold_status(
                            pid,
                            live.and_then(|v| match v {
                                Value::Threshold(n) => Some(n),
                                _ => None,
                            }),
                            stored,
                        ),
                    );
                }
                if let Some(v) = live {
                    caption(ui, trf!("On device · {0}", reading(pid, c, v)));
                }
                if let Some(v) = stored {
                    caption(ui, trf!("Saved · {0}", reading(pid, c, v)));
                }
                ui.separator();
                let can_save = savable(pid, c, value);
                if !can_save && matches!(c, Control::Threshold(_) | Control::BluetoothThreshold) {
                    caption(
                        ui,
                        tr("Choose a percentage on the slider to save it to the profile."),
                    );
                }
                let mut item = |title: &str, choice: Choice| {
                    if command(ui, title).clicked() {
                        action = choice;
                        ui.close();
                    }
                };
                if can_save {
                    item(tr("Save to profile"), Choice::Save);
                }
                if stored.is_some_and(|v| v != value) {
                    item(tr("Load saved value"), Choice::Load);
                }
                if live.is_some_and(|v| v != value) {
                    item(tr("Use device value"), Choice::Device);
                }
            })
            .response
            .on_hover_text(trf!("{0} · Profile options", tr(c.label())));
        });
    };
    if inline {
        let rect = ui.available_rect_before_wrap();
        let right = Rect::from_min_size(rect.right_top() - vec2(46., 1.), vec2(46., 28.));
        let mut menu = child(ui, right, "setting-options");
        menu.spacing_mut().interact_size.y = 24.;
        menu.spacing_mut().button_padding = vec2(4., 2.);
        options(&mut menu);
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = 25.;
            options(ui);
        });
    }
    action
}

pub(super) fn connection_guide(ui: &mut Ui, p: &crate::catalog::Product) {
    let alternatives = p
        .pc_routes()
        .map(|alt| notice(alt.connection_id()))
        .collect::<Vec<_>>();
    if alternatives.is_empty() {
        return;
    }
    // This can be the first line below the navigation bar. Leave room
    // above the font ascent for stacked accents.
    let ids = alternatives.join(" / ");
    let text = match p.variant {
        "PS" | "Xbox" => trf!("Use PC mode to change settings. Select {0}.", ids),
        _ if p.bluetooth && p.can_write() => trf!("For more device settings, use {0}.", ids),
        _ if p.bluetooth && matches!(p.family, "Speaker" | "Audio" | "Earbuds") => trf!(
            "For audio playback over Bluetooth, use system sound settings. Configure the device via {0}.",
            ids
        ),
        _ => trf!("To change device settings, use {0}.", ids),
    };
    let width = (ui.available_width() - 32.).clamp(1., 2. * 520. + CARD_COLUMN_GAP);
    ui.add_space(12.);
    centered_card_grid(ui, width, |ui| {
        if crate::catalog::onboard::bluetooth(p.pid) {
            caption(ui, support_text(p));
        }
        caption(ui, text);
    });
}

fn support_text(p: &crate::catalog::Product) -> String {
    if Language::current() == Language::English {
        return p.support();
    }
    p.support_labels()
        .iter()
        .map(|entry| match entry.strip_suffix(" (read only)") {
            Some(label) => trf!("{0} (read only)", tr(label)),
            None => tr(entry).to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn idle_power_toggle(pid: u16, c: Control) -> bool {
    c.tab_for(pid) == "Power"
        && matches!(control_group(c), "Dim Lighting" | "Wireless Power Saving")
}

// The live ARGB editor can replace the six stored slider rows only when
// inventory and every active live brightness read agree. Stored values
// remain available to profile editors and diagnostics.
pub(super) fn complete_argb_live_brightness(
    pid: u16,
    readings: &[(Control, Result<Value, String>, Option<Value>)],
) -> bool {
    let mut inventories = readings.iter().filter(|(c, _, _)| *c == Control::Ports);
    let Some((_, Ok(Value::Ports(ports)), _)) = inventories.next() else {
        return false;
    };
    if inventories.next().is_some() {
        return false;
    }
    let Some((address, count, _)) = crate::catalog::strips::spec(pid) else {
        return false;
    };
    if ports.limits(pid).is_err() {
        return false;
    }
    let mut live = [false; 6];
    for (control, value, _) in readings {
        if let Control::Zone { tx, zone } = *control {
            if !(26..=31).contains(&zone) {
                return false;
            }
            let i = usize::from(zone - 26);
            if tx != address
                || i >= usize::from(count)
                || ports.length(i) == 0
                || live[i]
                || !matches!(value, Ok(Value::Brightness(_)))
            {
                return false;
            }
            live[i] = true;
        }
    }
    live.iter().any(|&found| found) && (0..6).all(|i| live[i] == (ports.length(i) != 0))
}

// The same five timer values have different triggers. Keep the stable
// SilenceDetection and SilenceTimeout profile keys for all three seats.
pub(super) fn seat_sleep_source(pid: u16) -> Option<&'static str> {
    match pid {
        0xf64 | 0xf6d => Some("Sleep when the computer is idle"),
        0xf66 => Some("Sleep when no audio is playing"),
        _ => None,
    }
}

pub(super) fn control_title(pid: u16, c: Control) -> &'static str {
    match c {
        Control::FreeSpin => "Scrolling Mode",
        Control::Indicator(_) => "LED Indicator",
        Control::SilenceDetection => seat_sleep_source(pid).unwrap_or_else(|| c.label()),
        Control::SilenceTimeout if matches!(pid, 0xf64 | 0xf6d) => "Computer idle time",
        Control::SilenceTimeout if pid == 0xf66 => "Time without audio playback",
        _ => c.label(),
    }
}

fn threshold_status(pid: u16, live: Option<u8>, stored: Option<Value>) -> String {
    let percent = |v| power::threshold_percent_for(pid, v);
    let device = live.map_or_else(
        || tr("Device value unknown").to_owned(),
        |v| trf!("On device {0}%", percent(v)),
    );
    match stored {
        Some(Value::Threshold(v)) if live.map(percent) == Some(percent(v)) => {
            trf!("On device and in this profile · {0}%", percent(v))
        }
        Some(Value::Threshold(v)) => {
            trf!("{0} · Saved in this profile {1}%", device, percent(v))
        }
        _ if live.is_none() => trf!("{0} · Local draft only", device),
        _ => trf!("{0} · No saved value", device),
    }
}

pub(super) fn reading(pid: u16, c: Control, value: Value) -> String {
    if let Value::Threshold(raw) = value {
        return trf!("{0}% battery", power::threshold_percent_for(pid, raw));
    }
    if let (Control::Camera(p), Value::Optics(d)) = (c, value) {
        return camera::label(p, d);
    }
    if let Value::Picture(pic) = value {
        return camera::picture_label(pid, pic);
    }
    if let Value::MonitorLevel(level) = value
        && matches!(
            c,
            Control::Sidetone(
                crate::catalog::sidetone::Field::Level | crate::catalog::sidetone::Field::Inline
            ) | Control::Sound(crate::catalog::sound::Setting::SideLevel)
        )
        && crate::catalog::sidetone::percentage(pid)
    {
        return format!("{}%", crate::catalog::sidetone::display(pid, level));
    }
    if let (Control::Handedness(_), Value::Toggle(left)) = (c, value) {
        return if left {
            tr("Left-Handed")
        } else {
            tr("Right-Handed")
        }
        .into();
    }
    if let (Control::FreeSpin, Value::Toggle(free)) = (c, value) {
        tr(crate::catalog::scroll::MODES[usize::from(free)]).to_owned()
    } else {
        control_value(value)
    }
}

/// Only a single registered whole-device level can own the native master.
/// Regions, linked effects and separate power banks keep their own adapters.
fn single_native_brightness(p: &crate::catalog::Product) -> Option<Control> {
    if p.dedicated()
        || p.bluetooth
        || crate::catalog::scenes::candidate(p.pid)
        || crate::studio::quick::separate_brightness(p.pid)
        || crate::catalog::system::dual_power(p.pid)
        || crate::catalog::strips::spec(p.pid).is_some()
    {
        return None;
    }
    let mut levels = p
        .controls
        .iter()
        .copied()
        .filter(|c| c.tab_for(p.pid) == "Lighting" && control_group(*c) == "Brightness");
    let c = levels.next()?;
    (levels.next().is_none()
        && matches!(c, Control::Brightness { zone: 0 | 5, .. })
        && !c.read_only())
    .then_some(c)
}

/// Keep exact raw values when merely drawing; zero is the native off value.
fn native_brightness_edit(ui: &mut Ui, level: &mut u8, header: CardHeaderSwitch) {
    let mut on = *level != 0;
    let mut percent = i32::from(crate::brightness::percent(*level));
    let id = ui.id().with("single-native-brightness");
    if on {
        ui.data_mut(|d| d.insert_temp(id, *level));
    }
    let restore = ui
        .data(|d| d.get_temp::<u8>(id))
        .unwrap_or_else(|| crate::brightness::level(33));
    let toggled = header.show(ui, &mut on, tr("Enabled")).changed();
    let changed = brightness_level_fields(
        ui,
        on,
        &mut percent,
        toggled,
        Some(i32::from(crate::brightness::percent(restore))),
    );
    if toggled || changed {
        *level = if !on {
            0
        } else if toggled && !changed {
            restore
        } else {
            crate::brightness::level(percent as u8)
        };
    }
}

/// Only verified card-level switches qualify. The group must have exactly
/// one hardware control, or an explicitly recognized master plus its level.
pub(in crate::ui) fn header_control(
    p: &crate::catalog::Product,
    tab: &str,
    group: &str,
) -> Option<Control> {
    let pid = p.pid;
    if group == "Sensitivity" && tab == "Performance" && !crate::catalog::two_way_dpi(pid) {
        let stages = p
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::Stages { .. }));
        return if crate::catalog::can_resize_stages(pid) && stages.is_some() {
            stages
        } else if crate::catalog::local_stages(pid) && stages.is_none() {
            p.controls
                .iter()
                .copied()
                .find(|c| matches!(c, Control::Dpi { .. }))
        } else {
            None
        };
    }
    if tab == "Lighting" && group == "Brightness" {
        return single_native_brightness(p);
    }
    if matches!(
        group,
        "Scroll Wheel"
            | "Gaming Mode"
            | "Brightness"
            | "Effects"
            | "Circularity Mode"
            | "D-pad Directions"
    ) {
        return None;
    }
    let mut controls = p
        .controls
        .iter()
        .copied()
        .filter(|c| c.tab_for(pid) == tab && control_group(*c) == group);
    let first = controls.next()?;
    let multiple = controls.next().is_some();
    // A separate switch and level belong to the same master card only
    // where the existing protocol explicitly models that relationship.
    let c = if multiple {
        use crate::catalog::{sidetone, sound, timers};
        let mut masters = p.controls.iter().copied().filter(|c| {
            c.tab_for(pid) == tab
                && control_group(*c) == group
                && matches!(
                    c,
                    Control::Sidetone(sidetone::Field::Enabled)
                        | Control::Sound(sound::Setting::Sidetone | sound::Setting::Power)
                        | Control::Timer(timers::Field::Dim | timers::Field::Automatic, _)
                        | Control::Oled(crate::catalog::oled::Setting::Active)
                        | Control::SilenceDetection
                        | Control::MicMute
                        | Control::MicrophoneMute
                        | Control::Camera(crate::catalog::camera::Property::Isp(
                            crate::catalog::camera::Feature::Hdr
                        ))
                )
        });
        let candidate = masters.next()?;
        if masters.next().is_some() {
            return None;
        }
        candidate
    } else {
        first
    };
    if c.read_only() {
        return None;
    }
    use crate::catalog::{
        display::Panel,
        dsp::{Field, Setting},
    };
    let eligible = match (c, starting_value(pid, c)) {
        (Control::Processor(Field::Multi | Field::Dial | Field::Eq), _) => false,
        (
            Control::Processor(_),
            Some(Value::Processor(
                Setting::Switch(_)
                | Setting::Gate(_)
                | Setting::Compressor(_)
                | Setting::Suppression { .. }
                | Setting::Reverb { .. }
                | Setting::DeEsser(_),
            )),
        ) => true,
        (
            Control::FreeSpin
            | Control::Handedness(_)
            | Control::FunctionRow { .. }
            | Control::BladeGame
            | Control::GameMode { .. },
            _,
        ) => false,
        (
            Control::System(
                crate::catalog::system::Field::Charge | crate::catalog::system::Field::AutoPair,
            ),
            _,
        ) => true,
        (Control::Tracking, _) => {
            crate::catalog::calibration::Family::for_pid(pid).is_some_and(|f| f.maximum().is_some())
        }
        (Control::Oled(crate::catalog::oled::Setting::Active), _) => true,
        (Control::Display(_), Some(Value::Panel(Panel::Counter(_) | Panel::Enabled(_)))) => true,
        (Control::Camera(prop), _)
            if (!multiple
                || prop
                    == crate::catalog::camera::Property::Isp(
                        crate::catalog::camera::Feature::Hdr,
                    ))
                && !camera::covers(pid, c) =>
        {
            use crate::catalog::camera::Property;
            matches!(prop, Property::Focus | Property::Exposure)
                && matches!(prop.draft(pid), Some(Value::Optics(d)) if d.auto.is_some())
                || matches!(prop, Property::Isp(f) if f.toggle())
                || prop == Property::LowLight
        }
        (
            Control::SilenceTimeout | Control::Sound(crate::catalog::sound::Setting::Idle),
            Some(Value::Sleep(_)),
        ) => power::zero_disables(pid),
        (
            _,
            Some(
                Value::Toggle(_)
                | Value::Haptics { .. }
                | Value::Motors(_)
                | Value::Optimizer(_)
                | Value::Cancellation { .. }
                | Value::Rotation(..)
                | Value::Dynamic(_),
            ),
        ) => true,
        (
            Control::Sidetone(_) | Control::Sound(crate::catalog::sound::Setting::SideLevel),
            Some(Value::MonitorLevel(_)),
        ) => {
            pid == crate::catalog::kraken::INLINE
                || crate::catalog::sidetone::avnera_steps(pid).is_some()
        }
        _ => false,
    };
    eligible.then_some(c)
}
pub(crate) fn control_group(c: Control) -> &'static str {
    match c {
        Control::BladeGame | Control::GameMode { .. } => crate::catalog::gaming::TITLE,
        #[cfg(not(target_os = "macos"))]
        Control::BoardLeds => "ARGB Port",
        #[cfg(not(target_os = "macos"))]
        Control::BoardColor(_) => "Static color",
        Control::Seiren(s) => s.group(),
        Control::Mixer(zone) => crate::catalog::mixer::group(zone),
        Control::BluetoothLight => "Brightness",
        Control::BluetoothSleep => "Wireless Power Saving",
        Control::Sound(s) => s.group(),
        Control::MicrophoneMute | Control::MicrophoneVolume => "USB microphone",
        Control::MicMute => "Microphone",
        Control::Display(f) => f.group(),
        Control::Camera(p) => p.group(),
        Control::Gamepad(s) => s.group(),
        Control::HapticZone(_) => "Haptic zones",
        Control::Valkyrie(s) => s.group(),
        Control::Sidetone(_) => crate::catalog::valkyrie::SIDE,
        Control::GameChat => "Volume",
        Control::Listening(s) => s.group(),
        Control::Processor(s) => s.group(),
        Control::System(s) => s.group(),
        Control::PerformanceMode | Control::SystemFans => "Performance Modes",
        Control::Cancellation => crate::catalog::noise::GROUP,
        Control::Prompt(_) => crate::catalog::prompts::GROUP,
        Control::Oled(s) => s.group(),
        Control::Headset(s) => s.group(),
        Control::Pad(f) => f.group(),
        Control::Fan(_) | Control::Vent(_) => "Fan Control",
        Control::Radiator => "Fan",
        Control::Pump => "Pump",
        Control::Cooler(s) => s.label(),
        Control::CoolingLights => "Brightness",
        Control::Ports => "ARGB Port",
        Control::Dpi { .. } | Control::Stages { .. } | Control::BluetoothStages { .. } => {
            "Sensitivity"
        }
        Control::Polling(_) | Control::ProfilePolling(_) | Control::FastPolling { .. } => {
            "Polling Rate"
        }
        Control::Threshold(_) | Control::BluetoothThreshold => "Low Power Mode",
        Control::ReceiverQuality => Control::ReceiverLeds.label(),
        Control::FluxIndicator(_) | Control::FluxColor => "Power Indicator",
        Control::Indicator(_) => "LED Indicator",
        Control::Surface => "Mouse Mat Surface Calibration",
        Control::SurfaceTracking => "Smart Tracking",
        Control::Timer(which, _) if which.dim() => "Dim Lighting",
        Control::Timer(..)
        | Control::Sleep(_)
        | Control::BluetoothMouseSleep
        | Control::SilenceTimeout
        | Control::SilenceDetection => "Wireless Power Saving",
        Control::Brightness { .. } | Control::BladeBrightness | Control::Zone { .. } => {
            "Brightness"
        }
        Control::NxpLight
        | Control::Kraken { rgb: true }
        | Control::Effect { .. }
        | Control::BluetoothEffect { .. }
        | Control::Chroma(_) => "Effects",
        Control::SwitchOptimization => "Keyswitch Optimization",
        Control::Acceleration | Control::FreeSpin | Control::SmartReel | Control::Scroll(_) => {
            "Scroll Wheel"
        }
        _ => c.label(),
    }
}
// Share the same responsive rate row between the desktop and full-screen
// selectors. The caller supplies the connection-specific rates and limit.
pub(super) fn rate_choices(
    ui: &mut Ui,
    rates: &[u16],
    limit: u16,
    selected: Option<u16>,
) -> Option<u16> {
    numeric_choices(ui, rates, limit, selected, "Hz")
}
/// Preserve the dedicated profile's explicit re-selection signal.
pub(super) fn profile_rate_choices(
    ui: &mut Ui,
    selected: &mut u16,
    supported: &[u16],
    smart: bool,
) -> bool {
    ui.push_id(("polling-rates", smart), |ui| {
        if let Some(hz) = rate_choices(ui, supported, u16::MAX, Some(*selected)) {
            let same = *selected == hz;
            *selected = hz;
            return same;
        }
        false
    })
    .inner
}

pub(super) fn numeric_choices(
    ui: &mut Ui,
    rates: &[u16],
    limit: u16,
    selected: Option<u16>,
    unit: &str,
) -> Option<u16> {
    let available: Vec<_> = rates
        .iter()
        .copied()
        .filter(|&rate| rate <= limit)
        .collect();
    if available.is_empty() {
        return None;
    }
    let labels: Vec<_> = available.iter().map(u16::to_string).collect();
    let names: Vec<_> = labels.iter().map(String::as_str).collect();
    let index = available.iter().position(|&rate| Some(rate) == selected);
    let strip = ui.push_id((unit, &available), |ui| {
        numeric_strip_click(ui, &names, index).map(|i| available[i])
    });
    strip
        .response
        .on_hover_text(format!("{} {unit}", names.join(" / ")));
    strip.inner
}
fn polling_editor(ui: &mut Ui, pid: u16, c: Control, hz: &mut u16, limit: u16) -> bool {
    let choice = rate_choices(ui, c.rates_for(pid), limit, Some(*hz));
    if let Some(rate) = choice {
        *hz = rate;
    }
    let clicked = choice.is_some();
    if c.rates_for(pid).iter().any(|hz| *hz > limit) {
        caption(
            ui,
            trf!(
                "Up to {0} Hz on this connection. Higher rates require a compatible receiver with one device paired.",
                limit
            ),
        );
    }
    clicked
}
/// Shared numeric bodies for power cards. The caller supplies the documented
/// range, step, and units; this never grants a new device capability.
pub(in crate::ui) fn power_minutes_fields<T: Copy + Into<i32> + TryFrom<i32>>(
    ui: &mut Ui,
    id: &str,
    minutes: &mut T,
    bounds: std::ops::RangeInclusive<T>,
    step: i32,
) -> bool {
    amount(ui, id, minutes, bounds, step, " min", true)
}

pub(in crate::ui) fn power_percent_fields<T: Copy + Into<i32> + TryFrom<i32>>(
    ui: &mut Ui,
    id: &str,
    percent: &mut T,
    bounds: std::ops::RangeInclusive<T>,
    step: i32,
) -> bool {
    amount(ui, id, percent, bounds, step, "%", true)
}

/// The profile stores seconds, while the catalog may report a fractional
/// minute. Preserve each caller's display projection and only commit an edit.
pub(super) fn sleep_minutes_fields(ui: &mut Ui, seconds: &mut u16, catalog: bool) {
    let mut minutes = if catalog {
        ((*seconds as f32 / 60.).round() as u16).clamp(1, 15) as u8
    } else {
        (*seconds / 60) as u8
    };
    let before = minutes;
    power_minutes_fields(ui, "sleep-min", &mut minutes, 1..=15, 1);
    if minutes != before {
        *seconds = u16::from(minutes) * 60;
    }
}

/// The caller owns the raw report or the stored percentage.
pub(super) fn threshold_percent_fields(
    ui: &mut Ui,
    percent: &mut u8,
    min: u8,
    max: u8,
    step: u8,
) -> bool {
    let id = if step == 5 {
        "threshold"
    } else {
        "threshold-atheris"
    };
    let before = *percent;
    power_percent_fields(ui, id, percent, min..=max, i32::from(step));
    *percent != before
}

pub(super) fn tracking_mode_header(
    ui: &mut Ui,
    header: CardHeaderSwitch,
    asymmetric: &mut bool,
) -> bool {
    header
        .dynamic(
            ui,
            asymmetric,
            tr("Smart Tracking"),
            tr("Asymmetric Cut-Off"),
        )
        .on_hover_text(tr("Set independent lift-off and landing distances."))
        .changed()
}

fn tracking_key(label: &str) -> String {
    preference_key("Calibration", "Smart Tracking", label)
}
fn saved_tracking(prefs: &Preferences, asymmetric: bool) -> Option<Distances> {
    let get = |label: &str| prefs.get(&tracking_key(label));
    let v = if asymmetric {
        let number = |label: &str| match get(label)? {
            Preference::Number(n) => u8::try_from(*n).ok(),
            _ => None,
        };
        Distances::Asymmetric {
            lift: number("Lift-Off Distance")?,
            land: number("Landing Distance")?,
        }
    } else {
        let Preference::Choice(level) = get("Tracking Distance")? else {
            return None;
        };
        Distances::Standard(["Low", "Medium", "High"].iter().position(|&s| s == level)? as u8 + 1)
    };
    v.validate().ok()?;
    Some(v)
}
pub(super) fn save_tracking(prefs: &mut Preferences, active: Distances) {
    if active.validate().is_err() || matches!(active, Distances::Surface(_)) {
        return;
    }
    prefs.insert(
        tracking_key("Asymmetric Cut-Off"),
        Preference::Toggle(matches!(active, Distances::Asymmetric { .. })),
    );
    match active {
        Distances::Surface(_) => (),
        Distances::Standard(n) => {
            let label = ["Low", "Medium", "High"][usize::from(n - 1)];
            prefs.insert(
                tracking_key("Tracking Distance"),
                Preference::Choice(label.into()),
            );
        }
        Distances::Asymmetric { lift, land } => {
            prefs.insert(
                tracking_key("Lift-Off Distance"),
                Preference::Number(lift.into()),
            );
            prefs.insert(
                tracking_key("Landing Distance"),
                Preference::Number(land.into()),
            );
        }
    }
}
// Keep both handles on a fixed 0–100% scale. Remember the handle for
// the entire drag, even when the two values are just one point apart.
fn trigger_range(ui: &mut Ui, start: &mut u8, end: &mut u8) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Start"));
        ui.add(
            DragValue::new(start)
                .update_while_editing(false)
                .range(0..=end.saturating_sub(1))
                .suffix("%"),
        );
        ui.label(tr("End"));
        ui.add(
            DragValue::new(end)
                .update_while_editing(false)
                .range(start.saturating_add(1)..=100)
                .suffix("%"),
        );
    });
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click_and_drag());
    let y = rect.center().y;
    let x = rect.left() + 8.;
    let span = (rect.width() - 16.).max(1.);
    let pos = |n: u8| x + span * f32::from(n) / 100.;
    if (response.clicked() || response.is_pointer_button_down_on() || response.dragged())
        && let Some(at) = response.interact_pointer_pos()
    {
        let id = response.id.with("start-handle");
        let left = ui.data_mut(|cache| {
            *cache.get_temp_mut_or_insert_with(id, || at.x <= (pos(*start) + pos(*end)) / 2.)
        });
        let pct = (((at.x - x) / span).clamp(0., 1.) * 100.).round() as u8;
        if left {
            *start = pct.min(end.saturating_sub(1));
        } else {
            *end = pct.max(start.saturating_add(1));
        }
    }
    if !response.is_pointer_button_down_on() {
        ui.data_mut(|cache| cache.remove::<bool>(response.id.with("start-handle")));
    }
    let painter = ui.painter();
    let track = Rect::from_min_size(pos2(rect.left(), y - 3.), vec2(rect.width(), 6.));
    painter.rect_filled(track, 3, SELECTED);
    painter.rect_filled(
        track.with_min_x(pos(*start)).with_max_x(pos(*end)),
        3,
        GREEN,
    );
    for n in [*start, *end] {
        painter.circle_filled(pos2(pos(n), y), 8., GREEN);
    }
}

// The live and saved editors both visit switches before their dependent
// fields. A model without the switch keeps its own slider available.
#[derive(Default)]
struct DependentControls {
    dim_off: bool,
    sleep_off: bool,
    monitor_off: bool,
    hdr_off: bool,
    manual_focus: bool,
    manual_exposure: bool,
}
impl DependentControls {
    fn gate(&mut self, ui: &mut Ui, control: Control, value: Value) {
        use crate::catalog::camera::{Feature::*, Property};
        use crate::catalog::timers::Field;
        if let (Control::Camera(p), Value::Optics(d)) = (control, value) {
            match p {
                Property::Isp(Hdr) => self.hdr_off = d.value == 0,
                Property::Focus => self.manual_focus = d.auto != Some(true),
                Property::Exposure => self.manual_exposure = d.auto != Some(true),
                Property::Isp(HdrMode) if self.hdr_off => ui.disable(),
                Property::Isp(FocusMode | Tracking) if self.manual_focus => ui.disable(),
                Property::Isp(Meter | Compensation | ExposureLimit) if self.manual_exposure => {
                    ui.disable()
                }
                _ => {}
            }
        }
        use crate::catalog::{
            sidetone::Field as Monitor, sound::Setting as Sound, valkyrie::Setting as Legacy,
        };
        match (control, value) {
            (Control::SilenceDetection | Control::Sound(Sound::Power), Value::Toggle(on)) => {
                self.sleep_off = !on
            }
            (
                Control::Sound(Sound::Sidetone)
                | Control::Sidetone(Monitor::Enabled)
                | Control::Valkyrie(Legacy::Monitoring),
                Value::Toggle(on),
            ) => self.monitor_off = !on,
            (
                Control::Sound(Sound::SideLevel)
                | Control::Sidetone(Monitor::Level)
                | Control::Valkyrie(Legacy::Sidetone(_)),
                _,
            ) if self.monitor_off => ui.disable(),
            (Control::SilenceTimeout | Control::Sound(Sound::Timeout), _) if self.sleep_off => {
                ui.disable()
            }
            _ => {}
        }
        let Control::Timer(field, _) = control else {
            return;
        };
        match (field, value) {
            (Field::Automatic, Value::Toggle(on)) => self.sleep_off = !on,
            (Field::GlobalDim | Field::Dim, Value::Toggle(on)) => self.dim_off = !on,
            (Field::DimTime(_), _) if self.dim_off => ui.disable(),
            (Field::SleepTime(_), _) if self.sleep_off => ui.disable(),
            _ => {}
        }
    }
}
pub(in crate::ui) const FUNCTION_ROW_OPTIONS: [&str; 2] = ["Function Keys", "Multimedia Keys"];

pub(in crate::ui) fn function_row_choice(ui: &mut Ui, multimedia: bool) -> Option<usize> {
    option_strip(ui, &FUNCTION_ROW_OPTIONS.map(tr), usize::from(multimedia))
}

fn wheel_mode(ui: &mut Ui, free: &mut bool) {
    if let Some(i) = option_strip(ui, &[tr("Tactile"), tr("Free-Spin")], usize::from(*free)) {
        *free = i != 0;
    }
}

/// Shared scrolling-mode rows. Dedicated profiles do not allow selecting
/// a disabled mode; catalog controls may re-enable it on selection.
pub(super) fn wheel_cycle_rows(
    ui: &mut Ui,
    cycle: &mut crate::catalog::scroll::Cycle,
    reenable: bool,
    hint: &str,
) {
    use crate::catalog::scroll::{DISABLE, MODES};
    let selected = usize::from(cycle.active);
    let names = MODES.map(tr);
    let next = if reenable {
        option_strip(ui, &names, selected)
    } else {
        enabled_option_strip_click(ui, &names, selected, |i| cycle.enabled & (1 << i) != 0)
    };
    if let Some(i) = next {
        cycle.pick(i as u8);
    }
    caption(ui, hint);
    for (n, name) in DISABLE.into_iter().enumerate() {
        let mut disabled = cycle.enabled & (1 << n) == 0;
        if ui
            .add_enabled_ui(disabled || cycle.enabled.count_ones() > 1, |ui| {
                check_option(ui, &mut disabled, tr(name))
            })
            .inner
            .changed()
        {
            cycle.disable(n as u8, disabled);
        }
    }
}

/// Both editors store zero-based wheel levels and display five steps.
pub(super) fn wheel_level_fields(ui: &mut Ui, raw: &mut u8) {
    let mut level = raw.saturating_add(1);
    if wheel_amount(ui, &mut level) {
        *raw = level.saturating_sub(1);
    }
}

fn wheel_cycle(ui: &mut Ui, cycle: &mut crate::catalog::scroll::Cycle) {
    wheel_cycle_rows(ui, cycle, true, tr("Disable up to two modes when cycling."));
}

fn wheel_title_row(ui: &mut Ui, label: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.set_min_height(24.);
        ui.label(RichText::new(label).color(color));
    });
}

pub(super) fn wheel_cycle_fields(
    ui: &mut Ui,
    cycle: &mut crate::catalog::scroll::Cycle,
    reenable: bool,
    description: &str,
    hint: &str,
) {
    wheel_title_row(ui, tr("SCROLLING MODE"), INK);
    caption(ui, description);
    wheel_cycle_rows(ui, cycle, reenable, hint);
}

/// A common subsection, not a shared hardware write. The dedicated profile
/// can disable it when Free-Spin is unavailable; catalog callers keep their
/// existing independently verified control readiness.
pub(super) fn wheel_switch_fields(ui: &mut Ui, reel: bool, on: &mut bool) {
    let (title, detail) = if reel {
        (
            "SMART-REEL",
            tr("Flick the wheel for free-spin. Tactile scrolling returns when the wheel stops."),
        )
    } else {
        (
            tr("SCROLL ACCELERATION"),
            tr("Amplifies your scrolling speed when in Free-Spinning mode."),
        )
    };
    field_switch(ui, on, title);
    caption(ui, detail);
}

pub(super) fn wheel_strength_fields(ui: &mut Ui, reel: bool, raw: &mut u8) {
    wheel_title_row(
        ui,
        if reel {
            tr("Choose how fast to spin the wheel to trigger Smart-Reel.")
        } else {
            tr("Acceleration Level")
        },
        SOFT,
    );
    wheel_level_fields(ui, raw);
}

/// Compact presentation for the shared Customize wheel card. The caller
/// still owns profile actions, live readiness and release-to-commit handling.
fn wheel_editor(ui: &mut Ui, c: Control, edit: &mut Value) -> bool {
    use crate::catalog::scroll::Field;
    match (c, edit) {
        (Control::FreeSpin, Value::Toggle(free)) => {
            wheel_title_row(ui, tr("SCROLLING MODE"), INK);
            caption(
                ui,
                tr("Use tactile steps for precision or free-spin for speed."),
            );
            wheel_mode(ui, free);
        }
        (Control::Scroll(Field::Mode), Value::WheelModes(cycle)) => {
            wheel_cycle_fields(
                ui,
                cycle,
                true,
                tr("Select a wheel mode and customize the modes available when cycling."),
                tr("Disable up to two modes when cycling."),
            );
        }
        (Control::SmartReel | Control::Acceleration, Value::Toggle(on)) => {
            wheel_switch_fields(ui, c == Control::SmartReel, on);
        }
        (Control::Scroll(Field::Reel | Field::Acceleration), Value::WheelLevel(raw)) => {
            wheel_strength_fields(ui, c == Control::Scroll(Field::Reel), raw);
        }
        _ => return false,
    }
    true
}

pub(super) fn tracking_editor(
    ui: &mut Ui,
    pid: u16,
    sensor: &mut Distances,
    tracking_modes: [Option<Distances>; 2],
    header: Option<CardHeaderSwitch>,
) {
    use crate::catalog::calibration::Distances::*;
    if matches!(sensor, Surface(_)) {
        caption(ui, tr("Calibrated surface"));
        return;
    }
    let Some(family) = crate::catalog::calibration::Family::for_pid(pid) else {
        return;
    };
    let mut asymmetric = matches!(sensor, Asymmetric { .. });
    let id = ui.id().with(("calibration", pid));
    let changed = family.maximum().is_some()
        && if let Some(header) = header {
            tracking_mode_header(ui, header, &mut asymmetric)
        } else {
            ui.horizontal_wrapped(|ui| {
                let changed =
                    check_option(ui, &mut asymmetric, tr("Enable Asymmetric Cut-off")).changed();
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.), Sense::hover());
                help(
                    ui,
                    r.center(),
                    tr("Set independent lift-off and landing distances."),
                );
                changed
            })
            .inner
        };
    if changed {
        let was = *sensor;
        *sensor = ui.data_mut(|d| {
            d.insert_temp(id.with(!asymmetric), was);
            d.get_temp(id.with(asymmetric))
                .or(tracking_modes[usize::from(asymmetric)])
                .filter(|v| family.supports(*v))
                .unwrap_or_else(|| family.fallback(asymmetric))
        });
    }
    ui.add_space(8.);
    if !family.supports(*sensor) {
        ui.label(tr("Unknown tracking distance"));
        return;
    }
    tracking_editor_body(ui, family, sensor);
}
pub(super) fn tracking_defaults(
    p: &crate::catalog::Product,
    ps: Option<&crate::product::Profiles>,
    live: Option<Value>,
) -> Option<(Distances, [Option<Distances>; 2])> {
    let family = crate::catalog::calibration::Family::model(p.model)?;
    let prefs = ps.and_then(|v| v.preferences.get(&v.selected));
    let modes = [false, true].map(|a| {
        prefs
            .and_then(|p| saved_tracking(p, a))
            .filter(|d| family.supports(*d))
    });
    let asymmetric = matches!(
        prefs.and_then(|v| v.get(&tracking_key("Asymmetric Cut-Off"))),
        Some(Preference::Toggle(true))
    );
    let smart = |value| match value {
        Value::Tracking(d) if !matches!(d, Distances::Surface(_)) && family.supports(d) => Some(d),
        _ => None,
    };
    let current = ps
        .and_then(|v| v.settings.get(&v.selected))
        .and_then(|maps| maps.get(&p.pid))
        .and_then(|m| m.get(&setting_key(Control::Tracking)))
        .copied()
        .and_then(smart)
        .or(modes[usize::from(asymmetric)])
        .or_else(|| live.and_then(smart))
        .unwrap_or_else(|| family.fallback(false));
    Some((current, modes))
}

fn tracking_caption(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).size(14.).color(INK));
}

pub(super) fn asymmetric_fields(ui: &mut Ui, lift: &mut u8, land: &mut u8, limit: u8) {
    tracking_caption(ui, tr("LIFT-OFF DISTANCE"));
    if amount(ui, "lift", lift, 2..=limit, 1, "", true) {
        *land = (*land).min(*lift - 1);
    }
    tracking_caption(ui, tr("LANDING DISTANCE"));
    if amount(ui, "land", land, 1..=limit - 1, 1, "", true) {
        *lift = (*lift).max(*land + 1);
    }
}

/// Shared calibration body for catalog controls and the dedicated Naga page.
/// Both routes use the same diagram and distance editors; their save/read
/// workflows remain owned by their respective callers.
pub(super) fn tracking_editor_body(
    ui: &mut Ui,
    family: crate::catalog::calibration::Family,
    sensor: &mut Distances,
) -> bool {
    let before = *sensor;
    if !family.supports(*sensor) {
        ui.label(tr("Unknown tracking distance"));
        return false;
    }
    tracking_diagram(ui, family, *sensor);
    ui.add_space(8.);
    match sensor {
        Distances::Surface(_) => return false,
        Distances::Standard(distance) => {
            tracking_caption(ui, tr("TRACKING DISTANCE"));
            tracking_distance_rail(ui, family.levels(), distance);
        }
        Distances::Asymmetric { lift, land } => {
            let Some(limit) = family.maximum() else {
                return false;
            };
            asymmetric_fields(ui, lift, land, limit);
        }
    }
    *sensor != before
}

/// Illustrate selected settings, not a measured sensor height.
fn tracking_diagram(ui: &mut Ui, family: crate::catalog::calibration::Family, sensor: Distances) {
    let (lift, landing, lift_label) = match sensor {
        Distances::Surface(_) => return,
        Distances::Standard(distance) => {
            let levels = family.levels();
            let Some(index) = levels.iter().position(|&(n, _)| n == distance) else {
                return;
            };
            let fraction = (index + 1) as f32 / levels.len() as f32;
            (fraction, None, crate::i18n::uppercase(tr(levels[index].1)))
        }
        Distances::Asymmetric { lift, land } => {
            let Some(max) = family.maximum() else {
                return;
            };
            let max = f32::from(max);
            (
                f32::from(lift) / max,
                Some((
                    f32::from(land) / max,
                    format!("{} · {land}", tr("LANDING DISTANCE")),
                )),
                format!("{} · {lift}", tr("LIFT-OFF DISTANCE")),
            )
        }
    };
    // Keep translated labels above the plot. Adjacent values can be closer
    // together than one line of text on the 26-step sensor.
    let width = ui.available_width();
    let label_width = if landing.is_some() {
        width / 2. - 22.
    } else {
        width - 32.
    };
    let label = |s, ink| {
        ui.painter()
            .layout(s, FontId::proportional(12.), ink, label_width.max(1.))
    };
    let lift_label = label(lift_label, GREEN);
    let landing = landing.map(|(fraction, text)| (fraction, label(text, INK)));
    let legend = lift_label
        .size()
        .y
        .max(landing.as_ref().map_or(0., |(_, s)| s.size().y));
    let (r, _) = ui.allocate_exact_size(vec2(width, 126. + legend), Sense::hover());
    let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    painter.rect_filled(r, 3, Color32::from_gray(41));
    let left = r.left() + 12.;
    let right = r.right() - 12.;
    let base = r.bottom() - 16.;
    let center = r.center().x;
    let height = 96.;
    let y = |fraction: f32| base - height * fraction.clamp(0., 1.);
    let lift_y = y(lift);
    painter.rect_filled(
        Rect::from_min_max(pos2(left, lift_y), pos2(right, base)),
        0,
        Color32::from_rgba_unmultiplied(68, 214, 44, 12),
    );
    for fraction in [0.25, 0.5, 0.75, 1.] {
        painter.line_segment(
            [pos2(left, y(fraction)), pos2(right, y(fraction))],
            Stroke::new(1., Color32::from_gray(53)),
        );
    }
    let dashed = |at: f32, color: Color32| {
        let mut x = left;
        while x < right {
            painter.line_segment(
                [pos2(x, at), pos2((x + 6.).min(right), at)],
                Stroke::new(1.5, color),
            );
            x += 10.;
        }
    };
    painter.line_segment(
        [pos2(center, base), pos2(center, lift_y)],
        Stroke::new(1.5, GREEN),
    );
    dashed(lift_y, GREEN);
    painter.circle_filled(pos2(center, lift_y), 4.5, GREEN);
    painter.galley(pos2(left + 4., r.top() + 6.), lift_label, GREEN);
    if let Some((fraction, label)) = landing {
        let land_y = y(fraction);
        dashed(land_y, INK);
        painter.circle_filled(pos2(center, land_y), 4., INK);
        painter.galley(pos2(right - 4. - label.size().x, r.top() + 6.), label, INK);
    }
    painter.line_segment([pos2(left, base), pos2(right, base)], Stroke::new(2., SOFT));
    let mut x = left + 6.;
    while x <= right {
        painter.line_segment(
            [pos2(x, base + 2.), pos2(x - 6., base + 9.)],
            Stroke::new(1., EDGE),
        );
        x += 12.;
    }
}

/// Map the rail to the supported level indices, not raw protocol values.
fn tracking_distance_rail(ui: &mut Ui, levels: &[(u8, &str)], distance: &mut u8) {
    let Some(index) = levels.iter().position(|&(n, _)| n == *distance) else {
        ui.label(tr("Unknown tracking distance"));
        return;
    };
    let steps = levels.len().saturating_sub(1);
    if steps == 0 {
        return;
    }
    let mut fraction = index as f32 / steps as f32;
    let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
    let track = Rect::from_min_size(bounds.min, vec2(bounds.width(), 20.));
    let enabled = ui.is_enabled();
    if rail(
        ui,
        track,
        "tracking-distance",
        &mut fraction,
        steps as f32,
        enabled,
    ) {
        let selected = (fraction * steps as f32).round() as usize;
        if let Some(&(n, _)) = levels.get(selected) {
            *distance = n;
        }
    }
    for (i, &(_, name)) in levels.iter().enumerate() {
        let x = bounds.left() + 8. + (bounds.width() - 16.).max(1.) * i as f32 / steps as f32;
        let align = if i == 0 {
            Align2::LEFT_CENTER
        } else if i == steps {
            Align2::RIGHT_CENTER
        } else {
            Align2::CENTER_CENTER
        };
        text(
            ui,
            pos2(x, bounds.top() + 29.),
            align,
            crate::i18n::uppercase(tr(name)),
            14.,
            INK,
        );
    }
}

// The undocumented percentage grid retains its verified 12..=63 raw-byte
// limits. Present integral percentages; preserve the exact readback on idle.
fn legacy_threshold_raw(percent: u8) -> u8 {
    if percent >= power::threshold_percent(63) {
        63
    } else {
        ((u16::from(percent) * 255).div_ceil(100) as u8).clamp(12, 63)
    }
}

#[derive(Default, Clone, Copy)]
struct EditorOptions {
    tracking_modes: [Option<Distances>; 2],
    rate_limit: u16,
    views: crate::catalog::camera::Views,
    curves: crate::catalog::dsp::Presets,
    header: Option<CardHeaderSwitch>,
}
impl EditorOptions {
    fn for_control(mut self, c: Control, header: Option<(Control, CardHeaderSwitch)>) -> Self {
        self.header = header
            .filter(|(owner, _)| *owner == c)
            .map(|(_, slot)| slot);
        self
    }
}
fn value_editor(
    ui: &mut Ui,
    pid: u16,
    c: Control,
    edit: &mut Value,
    options: &mut StageOptions,
    EditorOptions {
        tracking_modes,
        rate_limit,
        views,
        curves,
        header,
    }: EditorOptions,
) {
    if matches!(c, Control::BladeGame | Control::GameMode { .. }) {
        super::product_page::settings::game_mode::picker(ui, edit);
        return;
    }
    match (c, edit) {
        (Control::SmartDimming, Value::SmartDimming(on, level)) => {
            let before = usize::from(*level / 25);
            let mut selected = before;
            dimming_fields(
                ui,
                on,
                &mut selected,
                crate::catalog::smart_dimming::unofficial_native(pid)
                    .then_some(FeatureDisclosure::UNOFFICIAL_NATIVE_BETA),
                true,
                |ui| {
                    caption(
                        ui,
                        tr(
                            "Auto-dim mouse lighting during use in wireless mode to conserve battery.",
                        ),
                    )
                },
            );
            if selected != before {
                *level = selected as u8 * 25;
            }
        }
        (Control::Ports, Value::Ports(p)) => super::ports::edit(ui, pid, p),
        (Control::CoolingLights, Value::CoolingLights(x, y)) => super::cooler::levels(ui, x, y),
        (Control::Cooler(part), Value::Cooler(v)) => super::cooler::modes(ui, part, v),
        (Control::Processor(s), Value::Processor(v)) => dsp::editor(ui, pid, s, v, &curves, header),
        (Control::Camera(_), Value::Framing(v)) => camera::framing(ui, v, views),
        #[cfg(not(target_os = "macos"))]
        (Control::BoardColor(_), Value::BoardColor(rgb)) => {
            if let Some(new) = super::preset::static_color(ui, Some(*rgb)) {
                *rgb = new;
            }
        }
        (Control::BluetoothLight, Value::LimitedBrightness(level)) => {
            let mut pct = ((u16::from(*level) * 100 + 76) / 153) as u8;
            let old = pct;
            card_slider(ui, "light", &mut pct, 0..=100, true);
            if pct != old {
                *level = ((u16::from(pct) * 153 + 50) / 100) as u8;
            }
        }
        (Control::BluetoothSleep, Value::PowerMinutes(minutes)) => {
            preset_choices(ui, minutes, &[0, 5, 15, 30, 45, 60], |n| {
                notice(Value::PowerMinutes(n).display())
            });
        }
        (
            Control::Sound(crate::catalog::sound::Setting::Haptic),
            Value::Haptics { enabled, level },
        ) => {
            master_switch(ui, header, enabled, tr("Enabled"));
            ui.add_enabled_ui(*enabled, |ui| {
                if pid == 0x51a {
                    card_slider(ui, "nari-intensity", level, 20..=100, *enabled);
                } else {
                    preset_choices(ui, level, &[1, 2, 3], |n| {
                        tr(["Low", "Medium", "High"][usize::from(n - 1)]).into()
                    });
                }
            });
        }
        (Control::NxpLight, Value::NxpLight(fx)) => super::preset::headset(ui, fx),
        (Control::HapticProfile, Value::HapticProfile(v)) => vibration::editor(ui, pid, v),
        (Control::HapticGain, Value::Monitor(pct)) => {
            caption(
                ui,
                tr(
                    "Set how strongly playback drives the headset’s haptics. Off mutes audio-driven feedback without changing the selected profile.",
                ),
            );
            preset_choices(ui, pct, &crate::catalog::vibration::GAIN, |gain| {
                if gain == 0 {
                    tr("Off").into()
                } else {
                    format!("{gain}%")
                }
            });
        }
        (Control::HapticZone(_), Value::Monitor(value)) => {
            amount(ui, "perception", value, 0..=100, 1, "%", true);
        }
        (Control::Haptics, Value::Haptics { enabled, level }) => {
            if master_switch(ui, header, enabled, tr("Enabled")).changed()
                && matches!(pid, 0xf45 | 0x567 | 0x568 | 0x59f)
            {
                *level = if *enabled { 4 } else { 0 };
            }
            if *enabled {
                card_slider(ui, "intensity", level, 1..=6, true);
            }
        }
        (
            Control::SilenceTimeout | Control::Sound(crate::catalog::sound::Setting::Idle),
            Value::Sleep(seconds),
        ) => {
            if power::zero_disables(pid) {
                let key = ui.make_persistent_id(("silence", pid));
                let mut on = *seconds != 0;
                if on {
                    ui.data_mut(|d| d.insert_temp(key, *seconds));
                }
                if master_switch(ui, header, &mut on, tr("Enabled")).changed() {
                    *seconds = if on {
                        ui.data(|d| d.get_temp::<u16>(key))
                            .filter(|&s| s != 0 && power::valid_silence_timeout(pid, s))
                            .unwrap_or(900)
                    } else {
                        0
                    };
                }
                if !on {
                    return;
                }
            }
            if let Some(presets) = power::silence_presets(pid) {
                preset_choices(ui, seconds, presets, |timeout| {
                    trf!("{0} min", timeout / 60)
                });
            } else {
                ui.label(tr("Enter power saving mode after (minutes)"));
                let mut n = (*seconds / 60).clamp(15, 60) as u8;
                let initial = n;
                power_minutes_fields(ui, "sleep-min", &mut n, 15..=60, 1);
                if n != initial {
                    *seconds = u16::from(n) * 60;
                }
            }
        }
        (Control::Sound(_), Value::Sleep(sec)) => {
            let mut minutes = (*sec / 60) as u8;
            let initial = minutes;
            power_minutes_fields(ui, "minutes", &mut minutes, 15..=60, 1);
            if minutes != initial {
                *sec = u16::from(minutes) * 60;
            }
        }
        (Control::AudioEnhancement, Value::AudioEnhancement(eq)) => nommo::editor(ui, eq),
        (_, Value::MicrophoneVolume(value) | Value::Monitor(value)) => {
            card_slider(ui, "monitor", value, 0..=100, true);
        }
        (Control::Display(f), Value::Panel(v)) => display::editor(ui, pid, f, v, header),
        (Control::Camera(p), Value::Optics(v)) => camera::dial(ui, p, v, header),
        (Control::Camera(_), Value::Picture(pic)) => camera::editor(ui, pid, pic),
        (Control::Camera(_), Value::Camera(value)) => {
            card_slider(ui, "image", value, 0..=255, true);
        }
        (Control::Gamepad(setting), Value::Trigger(t)) => {
            use crate::catalog::gamepad::Trigger;
            let mut digital = t.digital();
            if let Some(next) =
                option_strip(ui, &[tr("Analog"), tr("Digital")], usize::from(digital))
            {
                digital = next != 0;
            }
            if digital != t.digital() {
                let local = ui.id().with("previous-trigger");
                let previous = ui.data_mut(|data| {
                    let last = data.get_temp::<Trigger>(local);
                    data.insert_temp(local, *t);
                    last
                });
                *t = if let Some(other) = setting
                    .alternate()
                    .or(previous)
                    .filter(|v| v.digital() == digital && v.valid())
                {
                    other
                } else if digital {
                    Trigger::Digital {
                        point: 10,
                        rapid: false,
                    }
                } else {
                    Trigger::Analog { start: 0, end: 100 }
                };
            }
            match t {
                Trigger::Analog { start, end } => trigger_range(ui, start, end),
                Trigger::Digital { point, rapid } => {
                    ui.label(tr("Actuation point (%)"));
                    card_slider(ui, "actuation", point, 1..=100, true);
                    field_switch(ui, rapid, tr("Rapid Trigger"));
                }
            }
        }
        (Control::Gamepad(_), Value::UsbMode(current)) => {
            for mode in crate::catalog::gamepad::UsbMode::MODES {
                radio_value(
                    ui,
                    current,
                    mode,
                    format!("{}   ·   {}", tr(mode.label()), mode.shortcut()),
                );
                ui.indent(mode as u8, |ui| caption(ui, tr(mode.description())));
                ui.add_space(6.);
            }
        }
        (Control::Gamepad(_), Value::Motors(steps)) => {
            let key = ui.make_persistent_id(("motors", pid));
            let mut enabled = steps.iter().any(|&n| n > 0);
            if enabled {
                ui.data_mut(|d| d.insert_temp(key, *steps));
            }
            if master_switch(ui, header, &mut enabled, tr("Enabled")).changed() {
                *steps = if enabled {
                    ui.data(|d| d.get_temp(key)).unwrap_or([4; 4])
                } else {
                    [0; 4]
                };
            }
            if enabled {
                let mixed = steps.iter().any(|&n| n != steps[0]);
                if mixed {
                    caption(
                        ui,
                        tr("Motors are set individually. Moving the slider sets all four."),
                    );
                }
                let mut level = steps[0].max(1);
                if amount(ui, "motor-strength", &mut level, 1..=6, 1, "", true)
                    || (mixed && command(ui, trf!("Set all four to {0}", level)).clicked())
                {
                    *steps = [level; 4];
                }
                ui.collapsing(tr("Individual motors"), |ui| {
                    caption(
                        ui,
                        tr("Set a motor to 0 to mute it. The main slider adjusts all four together."),
                    );
                    for (index, label) in [tr("Right high"), tr("Left high"), tr("Right low"), tr("Left low")]
                        .into_iter()
                        .enumerate()
                    {
                        ui.label(label);
                        amount(ui, label, &mut steps[index], 0..=6, 1, "", true);
                    }
                });
            }
        }
        (Control::Gamepad(_), Value::Deadzone(n)) => {
            preset_choices(ui, n, &crate::catalog::gamepad::DEADZONES, |pct| {
                format!("{pct}%")
            });
            if *n < 7 {
                caption(
                    ui,
                    tr("A low deadzone can register movement while the stick is centered."),
                );
            }
        }
        (Control::Gamepad(_), Value::Clutch(n)) => {
            preset_choices(ui, n, &crate::catalog::gamepad::CLUTCH, |pct| {
                format!("{pct}%")
            });
            caption(
                ui,
                tr("Applies while the controller’s sensitivity clutch is held."),
            );
        }
        (Control::Gamepad(_), Value::Socd(mode)) => {
            caption(
                ui,
                tr("Choose how the D-pad handles opposite directions pressed together."),
            );
            for &option in crate::catalog::gamepad::socd_options(pid) {
                radio_value(ui, mode, option, tr(option.label()));
            }
        }
        (Control::PerformanceMode, Value::PerformanceMode(mode)) => cooling::editor(ui, pid, mode),
        (Control::Laptop(field), Value::Laptop(setting)) => {
            use crate::catalog::system::panel::{Field, Path, Setting};
            if let Some(values) = setting.choices() {
                preset_choices(ui, setting, &values, |v| tr(v.label()).into());
                if matches!(field, Field::Resolution | Field::Gpu) {
                    caption(ui, tr("Switches across all profiles after a restart."));
                } else if matches!(field, Field::LocalDimming | Field::Startup) {
                    caption(ui, tr(field.warning()));
                }
            } else if matches!(
                *setting,
                Setting::SingleResolution
                    | Setting::LocalDimming(None)
                    | Setting::StartupUnavailable
            ) {
                caption(ui, tr(setting.label()));
            } else if matches!(
                *setting,
                Setting::Gpu {
                    path: Path::Driver,
                    ..
                }
            ) {
                caption(
                    ui,
                    tr(
                        "The graphics driver manages this display. Use Manage Display Mode in NVIDIA Control Panel when available.",
                    ),
                );
            } else {
                caption(
                    ui,
                    tr("This configuration does not report a switchable pair of graphics modes."),
                );
            }
        }
        (Control::System(_), Value::Logo(mode)) => {
            use crate::catalog::system::Logo;
            preset_choices(ui, mode, &[Logo::Static, Logo::Breathing, Logo::Off], |v| {
                tr(v.name()).into()
            });
        }
        (Control::System(_), Value::Optimizer(rule)) => {
            if rule.battery_warning {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    tr("The laptop reports a battery compatibility warning. Check with Razer Support."),
                );
            }
            if rule.missing_override(pid) {
                caption(
                    ui,
                    format!("{} · {}", tr("Charge Limit"), notice(rule.display())),
                );
                caption(
                    ui,
                    tr(
                        "Read the charge settings again before editing. The one-time charge status is unavailable.",
                    ),
                );
                return;
            }
            if master_switch(ui, header, &mut rule.enabled, tr("Enabled")).changed()
                && !rule.enabled
                && let Some(full) = rule.full.as_mut()
            {
                *full = false;
            }
            ui.add_enabled_ui(rule.enabled, |ui| {
                ui.label(tr("Charge Limit"));
                amount(ui, "limit", &mut rule.limit, 50..=80, 5, "%", true);
                if let Some(once) = rule.full.as_mut() {
                    check_option(ui, once, tr("Allow One Full Charge"));
                    caption(
                        ui,
                        tr("After one full charge, the charge limit takes effect again."),
                    );
                }
            });
            caption(ui, tr("Applies across profiles."));
        }
        (Control::System(_), Value::VaporSleep { mode, minutes }) => {
            let mut on = *mode != 0;
            if check_option(ui, &mut on, tr("Keep lighting on during sleep")).changed() {
                *mode = u8::from(on);
                *minutes = 0;
            }
            if on {
                let mut timed = *mode == 2;
                if check_option(ui, &mut timed, tr("Switch off after")).changed() {
                    *mode = if timed { 2 } else { 1 };
                    *minutes = if timed { 10 } else { 0 };
                }
                if timed {
                    amount(ui, "lights-off", minutes, 1..=60, 1, " min", true);
                }
            }
        }
        (Control::GameChat, Value::MonitorLevel(n)) => {
            card_slider(ui, "game-chat", n, 0..=20, true);
            if command(ui, tr("Center")).clicked() {
                *n = 10;
            }
        }
        (
            Control::Listening(crate::catalog::listening::Field::BluetoothSwitch),
            Value::AudioMode(mode),
        ) => {
            use crate::catalog::listening::Mode;
            if *mode == Mode::Bluetooth {
                caption(
                    ui,
                    tr(
                        "Bluetooth is active. Use the source control on your device to switch back.",
                    ),
                );
            } else {
                let button = command(ui, tr("SWITCH TO BLUETOOTH MODE"));
                let width = ui.available_width().clamp(200., 366.);
                Popup::from_toggle_button_response(&button)
                    .width(width)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_width(width - 18.);
                        heading(ui, tr("Switch to Bluetooth mode?"));
                        ui.label(tr("The device will leave your current audio connection. Customization may be unavailable until you switch back."));
                        ui.add_space(10.);
                        ui.horizontal_wrapped(|ui| {
                            if primary(ui, tr("SWITCH"), true) {
                                *mode = Mode::Bluetooth;
                                ui.close();
                            }
                            if command(ui, tr("Cancel")).clicked() {
                                ui.close();
                            }
                        });
                    });
                caption(
                    ui,
                    tr("Use the source control on your device to return to USB or 2.4 GHz."),
                );
            }
        }
        (
            Control::Listening(crate::catalog::listening::Field::NommoSource),
            Value::AudioMode(mode),
        ) => {
            let choices = crate::catalog::listening::Field::NommoSource.choices();
            let labels = choices
                .iter()
                .map(|choice| tr(choice.label()))
                .collect::<Vec<_>>();
            let selected = choices
                .iter()
                .position(|choice| *choice == *mode)
                .unwrap_or(choices.len());
            if let Some(next) = option_strip(ui, &labels, selected) {
                *mode = choices[next];
            }
        }
        (Control::Listening(f), Value::AudioMode(mode)) => {
            for &m in f.choices() {
                radio_value(ui, mode, m, tr(m.label()));
            }
            if f == crate::catalog::listening::Field::Source {
                caption(
                    ui,
                    tr("Changes the active input immediately. Profiles leave the input unchanged."),
                );
            }
            if *mode == crate::catalog::listening::Mode::Smart {
                crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
                caption(
                    ui,
                    tr(
                        "While UnSynapsed is running, switch to low latency when a linked game opens and back to extended range when it closes.",
                    ),
                );
            }
        }
        (_, Value::Cancellation { state, level }) => {
            use crate::catalog::noise::{AMBIENT, ANC, adjustable};
            let key = ui.make_persistent_id(("cancellation", pid));
            let (mut mode, mut strength) = ui
                .data(|d| d.get_temp::<(u8, u8)>(key))
                .unwrap_or((ANC, 10));
            if *state != 0 {
                mode = *state;
            }
            if adjustable(pid) && *state == ANC {
                strength = *level;
            }
            let mut on = *state != 0;
            master_switch(ui, header, &mut on, tr("Enabled"));
            ui.add_enabled_ui(on, |ui| {
                preset_choices(ui, &mut mode, &[ANC, AMBIENT], |value| {
                    if value == ANC {
                        "ANC".into()
                    } else {
                        tr("Ambient").into()
                    }
                });
            });
            *state = if on { mode } else { 0 };
            if adjustable(pid) {
                if *state == ANC {
                    card_slider(ui, "anc-level", &mut strength, 1..=10, true);
                }
                *level = if *state == ANC { strength } else { 0 };
            }
            ui.data_mut(|d| d.insert_temp(key, (mode, strength)));
        }
        (
            Control::Sidetone(
                crate::catalog::sidetone::Field::Level | crate::catalog::sidetone::Field::Inline,
            )
            | Control::Sound(crate::catalog::sound::Setting::SideLevel),
            Value::MonitorLevel(n),
        ) => {
            use crate::catalog::sidetone;
            if crate::catalog::nxp::known(pid) {
                preset_choices(ui, n, &[0, 1, 2, 3, 4], |step| {
                    format!("{}%", sidetone::display(pid, step))
                });
                return;
            }
            let avnera = sidetone::avnera_steps(pid).is_some();
            if pid == crate::catalog::kraken::INLINE || avnera {
                let memory = ui.id().with(("inline-sidetone", pid));
                if *n > 0 {
                    ui.data_mut(|d| d.insert_temp(memory, *n));
                }
                let mut on = *n > 0;
                if master_switch(ui, header, &mut on, tr("Enabled")).changed() {
                    *n = if on {
                        ui.data(|d| d.get_temp::<u8>(memory))
                            .unwrap_or(if avnera { 4 } else { 8 })
                    } else {
                        0
                    };
                }
            }
            let mut v = sidetone::display(pid, *n);
            let before = v;
            let max = if sidetone::percentage(pid) { 100 } else { 15 };
            card_slider(ui, "monitor-volume", &mut v, 0..=max, true);
            if before != v
                && let Some(value) = sidetone::raw(pid, v)
            {
                *n = value;
            }
            if avnera {
                caption(
                    ui,
                    tr(
                        "This sets the headset level. Sidetone may require a voice app using the microphone.",
                    ),
                );
            }
        }
        (Control::Prompt(crate::catalog::prompts::Setting::Volume), Value::MonitorLevel(n)) => {
            card_slider(ui, "voice-prompt-volume", n, 1..=15, true);
        }
        (
            Control::Valkyrie(crate::catalog::valkyrie::Setting::Sidetone(max)),
            Value::MonitorLevel(n),
        ) => {
            amount(ui, "monitor-volume", n, 0..=max, 1, "", true);
        }
        (Control::Oled(s), Value::Oled(key, n)) if *key == s => {
            use crate::catalog::oled::Setting;
            if s == Setting::Saver {
                savers::picker(ui, n);
            } else if s == Setting::Brightness {
                ui.label(tr("This function applies to the entire OLED display."));
                amount(ui, "oled", n, Setting::minimum(pid)..=100, 1, "%", true);
            } else if matches!(s, Setting::Home | Setting::Dim) {
                preset_choices(ui, n, s.choices(pid), |choice| {
                    if choice == 0 {
                        notice(s.describe(choice))
                    } else if s == Setting::Home {
                        trf!("{0} sec", u16::from(choice) * 5)
                    } else {
                        trf!("{0} min", choice)
                    }
                });
            } else if s == Setting::Warning {
                preset_choices(ui, n, s.choices(pid), |choice| notice(s.describe(choice)));
            } else {
                preset_choices(ui, n, s.choices(pid), |choice| notice(s.describe(choice)));
                if s == Setting::Active {
                    caption(
                        ui,
                        tr(
                            "Select a stored display mode. Live media and system readings require a data source.",
                        ),
                    );
                }
            }
        }
        (Control::Subwoofer, Value::Subwoofer(n)) => {
            amount(ui, "subwoofer", n, 1..=7, 1, "", true);
        }
        (Control::Headset(s), Value::Headset(field, raw)) if s == *field => {
            if s == crate::catalog::headset::Setting::Cycle {
                caption(
                    ui,
                    tr(
                        "Keep the active mode enabled while choosing the functions to cycle through.",
                    ),
                );
                for (i, &(_, label)) in s.options().iter().enumerate() {
                    let mut enabled = *raw & (1 << i) != 0;
                    let last = enabled && raw.count_ones() == 1;
                    if ui
                        .add_enabled_ui(!last, |ui| check_option(ui, &mut enabled, tr(label)))
                        .inner
                        .changed()
                    {
                        *raw ^= 1 << i;
                    }
                }
            } else {
                for &(option, label) in s.options() {
                    radio_value(ui, raw, option, tr(label));
                }
            }
        }
        (Control::Gamepad(_), Value::Sleep(seconds)) => {
            preset_choices(ui, seconds, &crate::catalog::gamepad::TIMEOUTS, |sec| {
                trf!("{0} min", sec / 60)
            });
        }
        (Control::BluetoothStages { editable: true }, value @ Value::Stages { .. }) => {
            if let Some(field) = PRODUCTS
                .get(&pid)
                .and_then(|p| crate::panels::sensitivity(p.model))
            {
                sensitivity::catalog(ui, pid, field.max as u16, value, options, header);
            }
        }
        (Control::Dpi { max, .. }, value @ Value::Dpi(..))
        | (Control::Stages { max, .. }, value @ Value::Stages { .. }) => {
            let prior = *value;
            sensitivity::catalog(ui, pid, max, value, options, header);
            // The editor only draws active rows. An untouched hidden row
            // in a hardware report must not trigger a stage-table write.
            if let (
                Value::Stages {
                    active: a,
                    count: n,
                    dpi: x,
                },
                Value::Stages {
                    active: b,
                    count: m,
                    dpi: y,
                },
            ) = (prior, *value)
                && (a, n) == (b, m)
                && x.get(..n as usize) == y.get(..m as usize)
            {
                *value = prior;
            }
        }
        (_, Value::Polling(hz)) => {
            polling_editor(ui, pid, c, hz, rate_limit);
        }
        (Control::Rotation, Value::Rotation(on, degrees)) => {
            sensor::rotation(ui, on, degrees, header)
        }
        (Control::Dynamic, Value::Dynamic(config)) => sensor::dynamic(ui, config, header),
        (Control::SurfaceTracking, Value::SurfaceTracking(level)) => {
            let mut manual = level.is_some();
            let id = ui.id().with(("lift-off", pid));
            preset_choices(ui, &mut manual, &[false, true], |manual| {
                tr(if manual {
                    "Manual Calibration"
                } else {
                    "Automatic"
                })
                .into()
            });
            match (manual, *level) {
                (true, None) => *level = Some(ui.data(|d| d.get_temp::<u8>(id)).unwrap_or(3)),
                (false, Some(n)) => {
                    ui.data_mut(|d| d.insert_temp(id, n));
                    *level = None;
                }
                _ => {}
            }
            if let Some(n) = level {
                ui.label(tr("Lift-off range"));
                card_slider(ui, "lift-off-range", n, 1..=10, true);
            }
        }
        (Control::Tracking, Value::Tracking(sensor)) => {
            tracking_editor(ui, pid, sensor, tracking_modes, header)
        }
        (Control::FreeSpin, Value::Toggle(free)) => {
            wheel_mode(ui, free);
        }
        (Control::Scroll(_), Value::WheelModes(cycle)) => {
            wheel_cycle(ui, cycle);
        }
        (Control::Scroll(_), Value::WheelLevel(raw)) => {
            let mut level = raw.saturating_add(1);
            if amount(ui, "wheel-force", &mut level, 1..=5, 1, "", true) {
                *raw = level - 1;
            }
        }
        (Control::Seiren(s), Value::Seiren(field, index)) if s == *field => {
            if let Some(i) = option_strip(
                ui,
                &s.options().iter().map(|v| tr(v)).collect::<Vec<_>>(),
                usize::from(*index),
            ) {
                *index = i as u8;
            }
            if s == crate::catalog::seiren::Field::Tap && *index == 1 {
                caption(
                    ui,
                    tr(
                        "Double-tap to cycle the lighting effect. Hold to switch the dial function.",
                    ),
                );
            }
        }
        (Control::Handedness(_), Value::Toggle(left)) => {
            if let Some(i) = option_strip(
                ui,
                &[tr("Left-Handed"), tr("Right-Handed")],
                usize::from(!*left),
            ) {
                *left = i == 0;
            }
            caption(
                ui,
                tr(
                    "This changes the mouse’s primary button. Saved button assignments stay in place.",
                ),
            );
        }
        (Control::FunctionRow { selector, .. }, Value::Toggle(function)) => {
            if let Some(i) = function_row_choice(ui, !*function) {
                *function = i == 0;
            }
            if selector.is_some() {
                caption(
                    ui,
                    tr(
                        "This sets the keyboard’s function-row state. Some firmware only updates the indicator.",
                    ),
                );
            }
        }
        (Control::SwitchOptimization, Value::SwitchOptimization(gaming)) => {
            if let Some(i) = option_strip(ui, &[tr("Typing"), tr("Gaming")], usize::from(*gaming)) {
                *gaming = i != 0;
            }
        }
        (Control::MicMute | Control::MicrophoneMute, Value::Toggle(muted)) if header.is_some() => {
            // The wire value is mute, the card-level switch is microphone on.
            // Only invert the presentation, never the stored/protocol value.
            let mut enabled = !*muted;
            if master_switch(ui, header, &mut enabled, tr("Enabled")).changed() {
                *muted = !enabled;
            }
        }
        (_, Value::Toggle(on)) if header.is_some() => {
            master_switch(ui, header, on, tr(control_title(pid, c)));
        }
        (_, Value::Toggle(on)) if idle_power_toggle(pid, c) => {
            idle_power_switch(ui, on, tr(control_title(pid, c)));
        }
        (_, Value::Toggle(on)) => {
            let label = if *on { tr("On") } else { tr("Off") };
            field_switch(ui, on, label);
        }
        (Control::Timer(which, _), Value::Sleep(seconds)) => {
            use crate::catalog::timers::{Field, PRESETS, Range};
            let (Field::DimTime(range) | Field::SleepTime(range)) = which else {
                return;
            };
            match range {
                Range::Presets => {
                    let choices = PRESETS.map(|choice| u16::from(choice) * 60);
                    preset_choices(ui, seconds, &choices, |time| trf!("{0} min", time / 60));
                }
                Range::Minutes(min, max) => {
                    let mut n = (*seconds / 60).clamp(u16::from(min), u16::from(max)) as u8;
                    let initial = n;
                    power_minutes_fields(
                        ui,
                        if which.dim() {
                            "dim-after-min"
                        } else {
                            "sleep-after-min"
                        },
                        &mut n,
                        min..=max,
                        1,
                    );
                    if n != initial {
                        *seconds = u16::from(n) * 60;
                    }
                }
            }
        }
        (Control::Sleep(_) | Control::BluetoothMouseSleep, Value::Sleep(seconds))
            if power::short_timeouts(pid) =>
        {
            preset_choices(ui, seconds, &power::SHORT_TIMEOUTS, |time| {
                if time < 60 {
                    trf!("{0} sec", time)
                } else {
                    trf!("{0} min", time / 60)
                }
            });
        }
        (Control::Sleep(_) | Control::BluetoothMouseSleep, Value::Sleep(seconds))
            if !power::valid_timeout(pid, *seconds) =>
        {
            // Show exactly what the timer returned. Do not snap it to the
            // nearest minute on render or make that minute unselectable.
            let reading = if seconds.is_multiple_of(60) {
                trf!("{0} min", *seconds / 60)
            } else {
                trf!("{0} min {1} sec", *seconds / 60, *seconds % 60)
            };
            if !(60..=900).contains(seconds) {
                ui.label(trf!("Device reading · {0}", reading));
                caption(
                    ui,
                    tr(
                        "This reading is outside the 1–15 minute range. The actual sleep time is unknown.",
                    ),
                );
            } else {
                ui.label(reading);
            }
            caption(
                ui,
                tr("If you change this timer, UnSynapsed can’t restore the exact value shown."),
            );
            ui.horizontal_wrapped(|ui| {
                for minutes in 1..=15 {
                    ui.selectable_value(seconds, minutes * 60, trf!("{0} min", minutes));
                }
            });
        }
        (_, Value::Sleep(seconds)) => {
            sleep_minutes_fields(ui, seconds, true);
        }
        (_, Value::Threshold(level)) => {
            if let Some((min, max, step)) = power::threshold_grid(pid) {
                let mut percent = power::threshold_percent_for(pid, *level).clamp(min, max);
                if threshold_percent_fields(ui, &mut percent, min, max, step)
                    && let Some(raw) = power::threshold_raw(pid, percent.into())
                {
                    *level = raw;
                }
            } else {
                let mut percent = power::threshold_percent(*level);
                let before = percent;
                let range = power::threshold_percent(12)..=power::threshold_percent(63);
                if power_percent_fields(ui, "legacy-threshold", &mut percent, range, 1)
                    && percent != before
                {
                    *level = legacy_threshold_raw(percent);
                }
            }
        }
        (_, Value::ReceiverLeds(modes)) => {
            for (side, mode) in [tr("Left"), tr("Middle"), tr("Right")]
                .into_iter()
                .zip(modes)
            {
                ui.push_id(side, |ui| {
                    ui.label(side);
                    preset_choices(ui, mode, &[0, 1, 2, 3, 4], |m| {
                        tr(Value::receiver_label(m)).into()
                    });
                });
            }
        }
        (Control::FluxColor, Value::Effect(1, color)) => {
            if let Some(new) = super::preset::static_color(ui, Some(*color)) {
                *color = new;
            }
        }
        (Control::DischargeCurve, Value::Chemistry(kind)) => {
            ui.horizontal_wrapped(|ui| {
                for option in crate::catalog::power::Chemistry::OPTIONS {
                    radio_value(ui, kind, option, tr(option.name()));
                }
            });
        }
        (_, Value::Indicator(mode)) => {
            ui.vertical(|ui| {
                for m in 1..=3 {
                    radio_value(ui, mode, m, notice(Value::Indicator(m).display()));
                }
            });
        }
        (Control::Pad(f), v @ (Value::Effect(..) | Value::Preset(_))) => {
            super::preset::effect_editor(
                ui,
                pid,
                crate::catalog::pad::MODES,
                v,
                f != crate::catalog::pad::Field::Idle,
            );
        }
        (Control::Pad(_), v @ (Value::ChargingLevels(_) | Value::Brightness(_))) => {
            let (mut raw, mixed) = match *v {
                Value::ChargingLevels([x, y]) => (x, x != y),
                Value::Brightness(x) => (x, false),
                _ => unreachable!(),
            };
            let key = ui.id().with(("pad-level", c.label()));
            let mut on = raw != 0 || mixed;
            if field_switch(ui, &mut on, tr("Enabled")).changed() {
                raw = if on {
                    ui.data(|d| d.get_temp::<u8>(key)).unwrap_or(255)
                } else {
                    0
                };
            }
            if mixed {
                caption(
                    ui,
                    tr("The two levels differ. Adjust the slider to set both."),
                );
            }
            let mut pc = (u16::from(raw) * 100).div_ceil(255) as u8;
            let was = pc;
            card_slider(ui, "pad-level", &mut pc, 0..=100, true);
            if pc != was {
                raw = (u16::from(pc) * 255 / 100) as u8;
            }
            if raw != 0 {
                ui.data_mut(|d| d.insert_temp(key, raw));
            }
            if !mixed || pc != was || !on {
                *v = match *v {
                    Value::ChargingLevels(_) => Value::ChargingLevels([raw; 2]),
                    _ => Value::Brightness(raw),
                };
            }
        }
        (
            Control::Sound(crate::catalog::sound::Setting::Cosplay),
            v @ (Value::Effect(..) | Value::Preset(_)),
        ) => {
            caption(
                ui,
                tr("Choose the headset lighting for use away from a PC."),
            );
            super::preset::zone(ui, pid, crate::catalog::sound::cosplay::MASK, v);
        }
        (Control::BluetoothEffect { mask, .. }, v @ Value::Effect(..))
            if pid == crate::catalog::ble::PRO_TYPE =>
        {
            ui.horizontal_wrapped(|ui| {
                for (id, label) in [(1, "Static"), (2, "Breathing")] {
                    if mask & (1 << id) != 0 {
                        ui.selectable_value(v, Value::Effect(id, [255; 3]), tr(label));
                    }
                }
            });
        }
        (
            Control::Effect { mask, .. } | Control::BluetoothEffect { mask, .. },
            v @ (Value::Effect(..) | Value::Preset(_)),
        ) => super::preset::zone(ui, pid, mask, v),
        (Control::Kraken { rgb: true }, Value::Effect(id, rgb)) => {
            let before = *id;
            preset_choices(ui, id, &[0, 1, 2, 3], |i| {
                tr(["Off", "Static", "Breathing", "Spectrum"][usize::from(i)]).into()
            });
            if before != *id {
                if matches!(*id, 0 | 3) {
                    *rgb = [0; 3];
                } else if *rgb == [0; 3] {
                    *rgb = [68, 214, 44];
                }
            }
            if *id == 2 {
                ui.color_edit_button_srgb(rgb);
            }
            if let Some(new) = super::preset::static_color(ui, (*id == 1).then_some(*rgb)) {
                *id = 1;
                *rgb = new;
            }
        }
        (_, Value::Brightness(level)) => {
            if let Some(slot) = header
                && matches!(c, Control::Brightness { .. })
            {
                native_brightness_edit(ui, level, slot);
                return;
            }
            let mut percent = ((u16::from(*level) * 100 + 127) / 255) as u8;
            let initial = percent;
            card_slider(ui, "level", &mut percent, 0..=100, true);
            if percent != initial {
                *level = ((u16::from(percent) * 255 + 50) / 100) as u8;
            }
        }
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connected_hardware_rows_show_connection_and_charge_and_select_the_pid() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let first = 0x02b3;
        let second = 0x00aa;
        app.hardware.connected = vec![first, second];
        app.hardware
            .batteries
            .insert(second, (72, crate::catalog::Charge::Known(false)));
        app.hardware.select(first);
        let draw = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(620., 600.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(560.);
                    app.connected_devices(ui);
                },
            )
        };
        let shown = draw(&mut app, vec![]);
        let label = |expected: &str| {
            shown
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == expected => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {expected}"))
        };
        let first_row = label(PRODUCTS[&first].name);
        let second_row = label(PRODUCTS[&second].name);
        let connection = label(&app.hardware.connection_info(&PRODUCTS[&second]));
        let charge = label("72%");
        assert!(first_row.bottom() < second_row.top());
        assert!(second_row.bottom() < connection.top());
        assert!(charge.left() > second_row.right());
        let pos = second_row.center();
        for pressed in [true, false] {
            draw(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(app.hardware.selected, Some(second));
        assert!(app.pending.is_none());
    }

    #[test]
    fn hardware_read_controls_stays_visible_when_additional_controls_is_collapsed() {
        let ctx = Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.);
        let mut app = App::workspace(&ctx);
        let pid = 0x02b3;
        app.hardware.select(pid);
        app.hardware.connected.push(pid);
        assert!(Screen::dedicated(pid).is_none());
        assert!(!PRODUCTS[&pid].controls.is_empty());

        let draw = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(620., 1000.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(560.);
                    app.device_detail(ui, pid);
                },
            )
        };
        let labels = |frame: &FullOutput, name: &str| {
            frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == tr(name) => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let collapsed = draw(&mut app, vec![]);
        let read = labels(&collapsed, "Read controls");
        let open = labels(&collapsed, "Open device page");
        let additional = labels(&collapsed, "Additional controls");
        assert_eq!(read.len(), 1);
        assert_eq!(open.len(), 1);
        assert_eq!(additional.len(), 1);
        assert!(read[0].left() > open[0].right());
        assert!(read[0].bottom() < additional[0].top());
        assert_ne!(app.hardware.draft_profile.0, pid);

        // Expanding the control editor must not introduce a second read button.
        let pos = additional[0].center();
        for pressed in [true, false] {
            draw(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        let expanded = draw(&mut app, vec![]);
        assert_eq!(labels(&expanded, "Read controls").len(), 1);
        assert_eq!(app.hardware.draft_profile.0, pid);
        assert!(app.pending.is_none());
    }

    #[test]
    fn unfiltered_catalog_shows_six_connected_rows_in_centered_grid() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let connected: Vec<_> = PRODUCTS.keys().copied().take(6).collect();
        app.hardware.connected = connected.clone();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1000.))),
            ..Default::default()
        };
        let frame = crate::ui::offscreen_frame(&ctx, input, |ui| {
            scroll_page(ui, "catalog-test-page", |ui| {
                centered_card_grid(ui, 1220., |ui| {
                    shared_card_columns(ui, 2, true, |ui, column| {
                        if column == 0 {
                            card(ui, |ui| app.hardware.list(ui, &mut app.photos));
                        }
                    });
                });
            });
        });
        for pid in connected {
            let label = format!("{pid:04X}");
            assert!(
                frame.shapes.iter().any(|shape| matches!(
                    &shape.shape,
                    Shape::Text(t) if t.galley.text() == label.as_str()
                        && shape.clip_rect.contains_rect(t.visual_bounding_rect())
                )),
                "connected row {pid:04X} must be fully visible without scrolling"
            );
        }
        assert!(!app.hardware.connected_only);
    }

    #[test]
    fn connected_catalog_grows_with_filtered_rows() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut heights = Vec::new();
        app.hardware.connected_only = true;
        for count in [1, 5, 13] {
            app.hardware.connected = PRODUCTS.keys().copied().take(count).collect();
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 1300.))),
                ..Default::default()
            };
            let mut height = 0.;
            crate::ui::offscreen_frame(&ctx, input, |ui| {
                ui.set_width(620.);
                let top = ui.cursor().top();
                app.hardware.list(ui, &mut app.photos);
                height = ui.cursor().top() - top;
            });
            heights.push(height);
        }
        assert!(heights[1] - heights[0] >= 4. * CATALOG_ROW_HEIGHT);
        assert!(heights[2] - heights[1] >= 8. * CATALOG_ROW_HEIGHT);
        assert!(app.hardware.connected_only);
    }

    #[test]
    fn canceled_brightness_drag_never_changes_an_individual_editor() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x43;
        let p = &PRODUCTS[&pid];
        let controls = crate::catalog::quick_lighting::fixed_brightness_controls(pid);
        assert!(controls.len() >= 2);
        app.hardware.selected = Some(pid);
        let library = app.library.clone();
        let draw = |app: &mut App, events, focused| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    focused,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(460.);
                    app.fixed_zone_brightness(ui, p);
                },
            )
        };
        let frame = draw(&mut app, vec![], true);
        let center = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == "100%" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("brightness scale");
        let pos = pos2(114., center.y + 25.);
        let pointer = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let baseline = app.hardware.drafts.clone();
        draw(&mut app, vec![Event::PointerMoved(pos)], true);
        draw(&mut app, vec![pointer(true)], true);
        let dragging = draw(&mut app, vec![], true);
        let labels = |out: &FullOutput| {
            out.shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.text().ends_with('%') => {
                        Some(t.galley.text().to_owned())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_ne!(labels(&dragging), labels(&frame));
        assert_eq!(app.hardware.drafts, baseline);
        draw(&mut app, vec![pointer(false)], false);
        assert_eq!(labels(&draw(&mut app, vec![], true)), labels(&frame));
        assert_eq!(app.hardware.drafts, baseline);
        assert!(app.library == library && app.pending.is_none());
    }

    #[test]
    fn legacy_single_brightness_uses_shared_master_without_normalizing_raw_value() {
        let ctx = Context::default();
        for pid in [0x0221, 0x0c00] {
            let p = &PRODUCTS[&pid];
            let control = header_control(p, "Lighting", "Brightness").unwrap();
            assert!(matches!(control, Control::Brightness { zone: 5, .. }));
            for raw in [0, 1, 127, 128, 254, 255] {
                let mut level = raw;
                crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    let header = CardHeaderSwitch::reserve(ui, tr("Brightness"), None);
                    native_brightness_edit(ui, &mut level, header);
                });
                assert_eq!(level, raw);
            }
        }
        for pid in [0x0228, 0x02b3, 0x02b4, 0x0c01] {
            assert_eq!(single_native_brightness(&PRODUCTS[&pid]), None);
        }
    }

    #[test]
    fn shared_header_targets_only_eligible_card_masters() {
        assert!(matches!(
            header_control(&PRODUCTS[&0xa7], "Performance", "Sensitivity"),
            Some(Control::Stages { .. })
        ));
        assert!(matches!(
            header_control(&PRODUCTS[&0x46], "Performance", "Sensitivity"),
            Some(Control::Dpi { .. })
        ));
        for p in PRODUCTS.values().filter(|p| {
            crate::catalog::can_resize_stages(p.pid) && !crate::catalog::two_way_dpi(p.pid)
        }) {
            assert!(
                matches!(
                    header_control(p, "Performance", "Sensitivity"),
                    Some(Control::Stages { .. })
                ),
                "{:04X}",
                p.pid
            );
        }
        assert_eq!(
            header_control(&PRODUCTS[&0xa7], "Customize", "Scroll Wheel"),
            None
        );
        assert_eq!(
            header_control(&PRODUCTS[&0x58e], "Effects", "Noise Gate"),
            Some(Control::Processor(crate::catalog::dsp::Field::Gate))
        );
        for p in PRODUCTS.values() {
            for &c in &p.controls {
                let tab = c.tab_for(p.pid);
                let group = control_group(c);
                if matches!(c, Control::Oled(crate::catalog::oled::Setting::Active)) {
                    assert_eq!(header_control(p, tab, group), Some(c));
                }
                if let Some(master) = header_control(p, tab, group) {
                    assert!(p.controls.contains(&master));
                    assert_eq!(master.tab_for(p.pid), tab);
                    assert_eq!(control_group(master), group);
                    assert!(!master.read_only());
                }
            }
        }
    }

    #[test]
    fn argb_live_rows_require_every_active_port() {
        let ports = crate::catalog::strips::Ports {
            physical: [3, 0, 0, 8, 6, 74],
            configured: [6, 12, 12, 8, 6, 24],
        };
        let mut rows = vec![(Control::Ports, Ok(Value::Ports(ports)), None)];
        for zone in [26, 29, 30, 31] {
            rows.push((
                Control::Zone { tx: 0x3f, zone },
                Ok(Value::Brightness(255)),
                None,
            ));
        }
        assert!(complete_argb_live_brightness(
            crate::catalog::strips::USB,
            &rows
        ));
        let valid = rows.clone();
        rows[1].1 = Err("unavailable".into());
        assert!(!complete_argb_live_brightness(
            crate::catalog::strips::USB,
            &rows
        ));
        rows = valid.clone();
        rows.pop();
        assert!(!complete_argb_live_brightness(
            crate::catalog::strips::USB,
            &rows
        ));
        rows = valid.clone();
        rows.push((
            Control::Zone { tx: 0x3f, zone: 27 },
            Ok(Value::Brightness(255)),
            None,
        ));
        assert!(!complete_argb_live_brightness(
            crate::catalog::strips::USB,
            &rows
        ));
        rows = valid;
        let _ = rows.remove(0);
        assert!(!complete_argb_live_brightness(
            crate::catalog::strips::USB,
            &rows
        ));
    }

    #[test]
    fn wireless_argb_live_rows_follow_the_verified_port_inventory() {
        let pid = crate::catalog::strips::WIRELESS;
        let ports = crate::catalog::strips::Ports {
            physical: [12, 0, 24, 0, 0, 0],
            configured: [12, 0, 24, 0, 0, 0],
        };
        let row = |tx, zone| (Control::Zone { tx, zone }, Ok(Value::Brightness(128)), None);
        let mut rows = vec![
            (Control::Ports, Ok(Value::Ports(ports)), None),
            row(0x1f, 26),
        ];
        assert!(!complete_argb_live_brightness(pid, &rows));
        rows.push(row(0x1f, 28));
        assert!(complete_argb_live_brightness(pid, &rows));
        rows[2] = row(0x3f, 28);
        assert!(!complete_argb_live_brightness(pid, &rows));
        rows[2] = row(0x1f, 28);
        rows.push(row(0x1f, 29));
        assert!(!complete_argb_live_brightness(pid, &rows));
    }

    #[test]
    fn an_empty_inventory_requires_a_completed_scan() {
        let mut b = Browser::default();
        assert!(!b.inventory_current);
        b.refresh(Ok(crate::worker::Inventory::default()), false);
        assert!(b.inventory_current && b.connected_models().is_empty());
        b.refresh(Err("Unavailable".into()), false);
        assert!(!b.inventory_current);
        b.refresh(Ok(crate::worker::Inventory::default()), false);
        assert!(b.inventory_current);
    }

    #[test]
    fn smart_dimming_does_not_commit_a_click_without_a_unique_usb_arrival() {
        use crate::catalog::units::Unit;
        for (pid, radio) in [(0xaa, None), (0xab, Some(crate::pairing::DOCK_PRO))] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let master = radio.unwrap_or(pid);
            let unit = Unit::new(master, b"port", 1);
            app.open_product(pid);
            app.hardware.connected.push(master);
            if let Some(receiver) = radio {
                app.hardware.radios.insert(pid, receiver);
                app.hardware.connected.push(pid);
            }
            let before = Value::SmartDimming(true, 25);
            app.hardware
                .received(pid, Ok(vec![(Control::SmartDimming, Ok(before))]));
            let library = app.library.clone();
            for filter in [Some(("Lighting", "Smart Dimming")), None] {
                let frame = |app: &mut App, events| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            ui.set_width(560.);
                            app.product_controls(ui, pid, filter);
                        },
                    )
                };
                let warning = |out: &FullOutput| {
                    let text = tr("Could not verify the lighting controller. Refresh the device.");
                    out.shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == text))
                };
                app.hardware.arrivals.remove(&master);
                assert!(app.hardware.smart_dimming_arrival(pid).is_none());
                let out = frame(&mut app, vec![]);
                assert!(warning(&out));
                let pos = out
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == "50%" => {
                            Some(t.visual_bounding_rect().center())
                        }
                        _ => None,
                    })
                    .expect("Dimming percentage");
                frame(&mut app, vec![Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    frame(
                        &mut app,
                        vec![Event::PointerButton {
                            pos,
                            pressed,
                            button: PointerButton::Primary,
                            modifiers: Modifiers::NONE,
                        }],
                    );
                }
                assert_eq!(app.hardware.readings[0].2, Some(before));
                app.hardware.arrivals.insert(master, unit);
                assert_eq!(app.hardware.smart_dimming_arrival(pid), Some(unit));
                assert!(!warning(&frame(&mut app, vec![])));
                app.hardware.connected.push(pid);
                assert!(app.hardware.smart_dimming_arrival(pid).is_none());
                assert!(warning(&frame(&mut app, vec![])));
                app.hardware.connected.pop();
                assert!(app.pending.is_none() && app.confirmation.is_none());
                assert!(!app.writes.in_progress() && app.library == library);
            }
        }
    }

    #[test]
    fn switching_pages_cannot_seed_a_different_devices_edit_buffer() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.hardware.selected = Some(0xab);
        app.hardware.readings = vec![(
            Control::Threshold(0xff),
            Ok(Value::Threshold(77)),
            Some(Value::Threshold(64)),
        )];
        let before = app.hardware.readings.clone();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.product_controls(ui, 0xaa, Some(("Power", "Low Power Mode")));
        });
        assert_eq!(app.hardware.readings, before);
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }

    #[test]
    fn tracking_rail_preserves_supported_values_without_input() {
        use crate::catalog::calibration::Family;
        Language::French.activate();
        let ctx = Context::default();
        configure_fonts(&ctx);
        for family in [
            Family::LowHigh,
            Family::Orca,
            Family::Pixart,
            Family::PixartHeight,
            Family::Standard,
        ] {
            for &(level, _) in family.levels() {
                let mut distance = level;
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(520.);
                    tracking_distance_rail(ui, family.levels(), &mut distance);
                });
                assert_eq!(distance, level);
                for (_, title) in family.levels() {
                    let expected = crate::i18n::uppercase(tr(title));
                    assert!(
                        frame.shapes.iter().any(|shape| {
                            matches!(&shape.shape, Shape::Text(t) if t.galley.text() == expected)
                        }),
                        "{expected}"
                    );
                }
            }
        }
        Language::English.activate();
    }

    #[test]
    fn shared_tracking_editor_body_preserves_naga_standard_and_asymmetric_values() {
        use crate::catalog::calibration::Family;
        let ctx = Context::default();
        configure_fonts(&ctx);
        for mut sensor in [
            Distances::Standard(2),
            Distances::Asymmetric { lift: 13, land: 12 },
        ] {
            let before = sensor;
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(520.);
                assert!(!tracking_editor_body(ui, Family::Orca, &mut sensor));
            });
            assert_eq!(sensor, before);
        }
    }

    #[test]
    fn tracking_diagram_draws_selected_distances() {
        use crate::catalog::calibration::Family;
        let ctx = Context::default();
        configure_fonts(&ctx);
        for (family, sensor) in [
            (Family::LowHigh, Distances::Standard(3)),
            (Family::Orca, Distances::Asymmetric { lift: 13, land: 8 }),
            (Family::Pixart, Distances::Asymmetric { lift: 3, land: 2 }),
        ] {
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(520.);
                tracking_diagram(ui, family, sensor);
            });
            assert!(frame.shapes.iter().any(|shape| {
                matches!(&shape.shape, Shape::Text(t) if !t.galley.text().is_empty())
            }));
        }
    }

    #[test]
    fn narrow_tracking_diagram_keeps_adjacent_translated_labels_separate() {
        use crate::catalog::calibration::Family;
        let previous = Language::current();
        Language::French.activate();
        let ctx = Context::default();
        configure_fonts(&ctx);
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(230.);
            tracking_diagram(
                ui,
                Family::Orca,
                Distances::Asymmetric { lift: 26, land: 25 },
            );
        });
        previous.activate();
        let labels: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|shape| {
                if let Shape::Text(t) = &shape.shape {
                    Some(Rect::from_min_size(t.pos, t.galley.size()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(labels.len(), 2);
        assert!(!labels[0].intersects(labels[1]));
    }

    #[test]
    fn unknown_tracking_values_are_not_normalized_when_the_editor_opens() {
        use crate::catalog::calibration::Family;
        let pid = *PRODUCTS
            .keys()
            .find(|&&id| Family::for_pid(id) == Some(Family::Orca))
            .unwrap();
        let ctx = Context::default();
        for (lift, land) in [(0, 0), (13, 13), (27, 12), (26, 255)] {
            let reported = Value::Tracking(Distances::Asymmetric { lift, land });
            let mut edit = reported;
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(250.);
                value_editor(
                    ui,
                    pid,
                    Control::Tracking,
                    &mut edit,
                    &mut StageOptions::default(),
                    EditorOptions::default(),
                );
            });
            assert_eq!(edit, reported);
        }
    }

    #[test]
    fn tracking_asymmetric_fields_preserve_values_without_input() {
        let ctx = Context::default();
        let mut lift = 13;
        let mut land = 12;
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(520.);
            asymmetric_fields(ui, &mut lift, &mut land, 26);
        });
        assert_eq!((lift, land), (13, 12));
    }

    #[test]
    fn shared_phase2_fields_keep_profile_and_catalog_values_without_input() {
        let ctx = Context::default();
        style::configure(&ctx);
        for catalog in [false, true] {
            for width in [360., 520.] {
                let mut sleep = 125;
                let mut threshold = 15;
                let mut rate = 1000;
                let mut wheel = 4;
                crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(width);
                    sleep_minutes_fields(ui, &mut sleep, catalog);
                    assert!(!threshold_percent_fields(ui, &mut threshold, 5, 100, 5));
                    assert!(!profile_rate_choices(
                        ui,
                        &mut rate,
                        &[125, 500, 1000],
                        false
                    ));
                    wheel_level_fields(ui, &mut wheel);
                });
                assert_eq!((sleep, threshold, rate, wheel), (125, 15, 1000, 4));
            }
        }
    }

    #[test]
    fn polling_rate_strip_preserves_selection_without_input() {
        let ctx = Context::default();
        style::configure(&ctx);
        for width in [180., 250., 520.] {
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                assert_eq!(
                    rate_choices(ui, &[125, 250, 500, 1000, 2000, 4000], 2000, Some(1000)),
                    None
                );
                assert_eq!(rate_choices(ui, &[125, 500, 1000], 1000, Some(2000)), None);
                assert_eq!(rate_choices(ui, &[125, 500, 1000], 0, None), None);
                let mut delay = 27_u16;
                preset_choices(ui, &mut delay, &[0, 5, 15, 30, 45, 60], |n| n.to_string());
                preset_choices(ui, &mut delay, &[], |n| n.to_string());
                assert_eq!(delay, 27);
            });
        }
    }

    #[test]
    fn legacy_threshold_percentages_stay_within_verified_raw_limits() {
        for percent in power::threshold_percent(12)..=power::threshold_percent(63) {
            let raw = legacy_threshold_raw(percent);
            assert!((12..=63).contains(&raw));
            assert_eq!(power::threshold_percent(raw), percent);
        }
        assert_eq!(legacy_threshold_raw(4), 12);
        assert_eq!(legacy_threshold_raw(24), 63);
    }

    #[test]
    fn epic_chroma_alert_has_five_percent_endpoints_and_preserves_old_profiles() {
        let control = Control::Threshold(0xff);
        for pid in [0x003e, 0x003f] {
            let ctx = Context::default();
            style::configure(&ctx);
            assert_eq!(
                power_description(pid, control),
                Some("Flash the scroll wheel below this battery level (%)")
            );
            for raw in 0..=255 {
                assert_eq!(
                    profile_threshold(pid, raw),
                    (12..=63).contains(&raw).then_some(raw)
                );
            }
            for raw in [12, 13, 17, 63] {
                let expected = Value::Threshold(raw);
                let mut draft = expected;
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(240.);
                    value_editor(
                        ui,
                        pid,
                        control,
                        &mut draft,
                        &mut StageOptions::default(),
                        EditorOptions::default(),
                    );
                });
                assert_eq!(draft, expected);
                for label in ["5%", "25%"] {
                    assert!(
                        frame.shapes.iter().any(|item| {
                            matches!(&item.shape, Shape::Text(t) if t.galley.text() == label)
                        }),
                        "{pid:04x}: {label}"
                    );
                }
            }
            assert_eq!(reading(pid, control, Value::Threshold(63)), "25% battery");
            assert_eq!(
                threshold_status(pid, Some(12), Some(Value::Threshold(63))),
                "On device 5% · Saved in this profile 25%"
            );
        }
    }

    #[test]
    fn pro_click_family_uses_shared_power_controls_without_changing_readbacks() {
        for pid in [0xc7, 0xc8, 0xd0, 0xd1] {
            assert!(power::short_timeouts(pid));
            assert_eq!(power::threshold_grid(pid), None);
            for width in [240., 520.] {
                let ctx = Context::default();
                style::configure(&ctx);
                let mut threshold = Value::Threshold(12);
                let mut sleep = Value::Sleep(45);
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., width + 16., 360.)),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(width);
                        for (control, value) in [
                            (Control::Threshold(0x1f), &mut threshold),
                            (Control::Sleep(0x1f), &mut sleep),
                        ] {
                            ui.push_id(control.label(), |ui| {
                                value_editor(
                                    ui,
                                    pid,
                                    control,
                                    value,
                                    &mut StageOptions::default(),
                                    EditorOptions::default(),
                                );
                            });
                        }
                    },
                );
                assert_eq!(threshold, Value::Threshold(12));
                assert_eq!(sleep, Value::Sleep(45));
                for expected in [
                    trf!("{0} sec", 15),
                    trf!("{0} min", 10),
                    "4%".into(),
                    "24%".into(),
                ] {
                    assert!(
                        frame.shapes.iter().any(|item| {
                            matches!(&item.shape, Shape::Text(t) if t.galley.text() == expected)
                        }),
                        "{pid:04x}: {expected}"
                    );
                }
            }
        }
    }

    #[test]
    fn numeric_choices_fit_narrow_cards_and_the_fixed_device_row_at_each_scale() {
        let ctx = Context::default();
        style::configure(&ctx);
        let original = Language::current();
        let rates = [125, 500, 1000, 2000, 4000, 8000];
        let steps = [1, 10, 25, 50, 100, 200, 500];
        for &language in Language::ALL {
            language.activate();
            for scale in [0.71875, 1., 1.25, 1.5, 1.75, 2., 2.5] {
                let mut input = RawInput::default();
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                for (width, height, options, unit) in [
                    (180., 150., &steps[..], "DPI"),
                    (180., 150., &rates, "Hz"),
                    (295., 100., &rates, "Hz"),
                    // The dedicated device page has a fixed 36-point row.
                    (520., 36., &rates, "Hz"),
                ] {
                    let bounds = rect(Pos2::ZERO, 10., 10., width, height);
                    let frame = crate::ui::offscreen_frame(&ctx, input.clone(), |ui| {
                        let mut row = child(ui, bounds, "numeric");
                        assert_eq!(
                            numeric_choices(&mut row, options, u16::MAX, Some(500), unit),
                            None
                        );
                        assert!(
                            bounds.contains_rect(row.min_rect()),
                            "{language:?} at {scale}x {width}pt"
                        );
                    });
                    let labels: Vec<_> = frame
                        .shapes
                        .iter()
                        .filter_map(|shape| {
                            let Shape::Text(t) = &shape.shape else {
                                return None;
                            };
                            let text = Rect::from_min_size(t.pos, t.galley.size());
                            assert!(
                                shape.clip_rect.contains_rect(text),
                                "{language:?} at {scale}x {width}pt: {text:?}"
                            );
                            t.galley.text().parse::<u16>().ok()
                        })
                        .collect();
                    assert_eq!(labels, options, "{language:?} at {scale}x {width}pt");
                }
            }
        }
        original.activate();
    }

    #[test]
    fn wrapped_rate_clicks_address_their_own_row_and_respect_the_limit() {
        let ctx = Context::default();
        style::configure(&ctx);
        let draw = |events, limit| {
            let mut clicked = None;
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(180., 250.))),
                    ..Default::default()
                },
                |ui| {
                    clicked =
                        rate_choices(ui, &[125, 500, 1000, 2000, 4000, 8000], limit, Some(1000));
                },
            );
            (frame, clicked)
        };
        let (frame, clicked) = draw(vec![], 8000);
        assert_eq!(clicked, None);
        let pos = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == "8000" => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap();
        let click = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(
            draw(vec![Event::PointerMoved(pos), click(true)], 8000).1,
            None
        );
        assert_eq!(draw(vec![click(false)], 8000).1, Some(8000));
        assert_eq!(draw(vec![], 8000).1, None);
        assert_eq!(draw(vec![click(true)], 8000).1, None);
        assert_eq!(draw(vec![click(false)], 1000).1, None);
    }

    #[test]
    fn three_mode_wheel_translates_the_options_and_exclusions() {
        use crate::catalog::scroll::{Cycle, DISABLE, MODES};
        Language::Japanese.activate();
        let ctx = Context::default();
        configure_fonts(&ctx);
        let mut cycle = Cycle {
            active: 2,
            enabled: 5,
        };
        let original = cycle;
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(520.);
            wheel_cycle(ui, &mut cycle);
        });
        assert_eq!(cycle, original);
        for source in MODES.into_iter().chain(DISABLE) {
            let label = tr(source);
            assert_ne!(label, source);
            assert!(
                frame.shapes.iter().any(|shape| {
                    matches!(&shape.shape, Shape::Text(t) if t.galley.text() == label)
                }),
                "{label}"
            );
        }
        Language::English.activate();
    }

    #[test]
    fn compact_wheel_labels_preserve_values_at_each_width() {
        use crate::catalog::scroll::Field;
        for width in [240., 400., 520.] {
            let ctx = Context::default();
            let mut values = [
                (Control::FreeSpin, Value::Toggle(false)),
                (Control::SmartReel, Value::Toggle(true)),
                (Control::Scroll(Field::Reel), Value::WheelLevel(2)),
                (Control::Acceleration, Value::Toggle(false)),
                (Control::Scroll(Field::Acceleration), Value::WheelLevel(4)),
            ];
            let original = values;
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width + 20., 800.))),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    for (c, value) in &mut values {
                        ui.push_id(c.label(), |ui| {
                            assert!(wheel_editor(ui, *c, value));
                        });
                    }
                },
            );
            assert_eq!(values, original);
            for label in [
                "SCROLLING MODE",
                "SMART-REEL",
                "SCROLL ACCELERATION",
                "LOW",
                "MEDIUM",
                "HIGH",
            ] {
                assert!(
                    frame.shapes.iter().any(|shape| {
                        matches!(&shape.shape, Shape::Text(t) if t.galley.text().contains(label))
                    }),
                    "Missing {label} at {width}"
                );
            }
        }
    }

    #[test]
    fn threshold_editor_requires_a_live_rate_only_for_high_speed_device_edits() {
        use crate::{catalog::polling, pairing::HYPERPOLLING};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0xab;
        app.open_product(pid);
        app.hardware.connected = vec![pid];
        app.hardware.radios.insert(pid, HYPERPOLLING);
        let fast = polling::paired_mouse(pid, HYPERPOLLING, false, Some([2, 0, 2, 0])).unwrap();
        let mut stored = fast;
        if let Control::FastPolling { query, .. } = &mut stored {
            *query = polling::Query::Profile {
                slot: 1,
                receiver: Some((HYPERPOLLING, false)),
            };
        }
        let slow = *PRODUCTS[&pid]
            .controls
            .iter()
            .find(|c| c.label() == "Polling")
            .unwrap();
        let unknown = "refresh before changing Low Power Mode";
        let high = "1,000 Hz or less";
        let original_library = app.library.clone();
        for (rate, preview, warning) in [
            (None, false, Some(unknown)),
            (Some((fast, Err("No reply".into()))), false, Some(unknown)),
            (
                Some((stored, Ok(Value::Polling(500)))),
                false,
                Some(unknown),
            ),
            (Some((slow, Ok(Value::Polling(1000)))), false, Some(unknown)),
            (Some((fast, Ok(Value::Polling(2000)))), false, Some(high)),
            (Some((fast, Ok(Value::Polling(1000)))), false, None),
            (None, true, None),
        ] {
            app.product.preview = preview;
            app.product.edit_locally = preview;
            let mut rows = vec![(Control::Threshold(0xff), Ok(Value::Threshold(77)))];
            rows.extend(rate);
            app.hardware.received(pid, Ok(rows));
            for filter in [Some(("Power", "Low Power Mode")), None] {
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    if filter.is_some() {
                        // The device page collects diagnostics in the card's help
                        // menu, including when the live slider is disabled.
                        let card_id = ui.id().with("low-power-test-card");
                        begin_card_profiles(ui, card_id);
                        app.product_controls(ui, pid, filter);
                        let card = ui
                            .data(|d| d.get_temp::<CardProfiles>(card_id))
                            .expect("Low Power Mode card profile details");
                        assert_eq!(card.entries.len(), 1);
                        let entry = &card.entries[0];
                        assert!(
                            entry
                                .details
                                .iter()
                                .any(|detail| detail == "On device 30% · No saved value")
                        );
                        assert_eq!(
                            entry.snapshot,
                            (Value::Threshold(77), None, Some(Value::Threshold(77)))
                        );
                        if warning.is_some() {
                            assert!(entry.actions.is_empty());
                        } else {
                            assert!(
                                entry
                                    .actions
                                    .iter()
                                    .any(|(_, choice)| *choice == Choice::Save)
                            );
                        }
                        let at = ui.max_rect().right_top() + vec2(-17., 17.);
                        end_card_profiles(ui, card_id, at, "Set the battery threshold.");
                    } else {
                        app.product_controls(ui, pid, filter);
                    }
                });
                let has = |text: &str| {
                    frame.shapes.iter().any(
                        |s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains(text)),
                    )
                };
                // The unfiltered catalog still shows the diagnostic inline.
                assert_eq!(has("On device 30%"), filter.is_none());
                assert_eq!(has(unknown), warning == Some(unknown));
                assert_eq!(has(high), warning == Some(high));
                assert!(!app.writes.in_progress() && app.pending.is_none());
                assert!(app.library == original_library);
            }
        }
    }

    #[test]
    fn numeric_profile_menu_stays_beside_its_title_in_compact_cards() {
        let ctx = Context::default();
        let c = Control::HapticZone(crate::catalog::freyja::Zone::LeftLeg);
        let pid = 0xf45;
        let name = tr(control_title(pid, c));
        for width in [180., 520.] {
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                let mut card = child(
                    ui,
                    rect(Pos2::ZERO, 0., 0., width, 200.),
                    "numeric-profile-row",
                );
                let value = Value::Monitor(50);
                assert!(
                    profile_menu(
                        &mut card,
                        pid,
                        c,
                        value,
                        Some(value),
                        Some(value),
                        (true, false),
                    ) == Choice::Keep
                );
            });
            let find = |label: &str| {
                frame
                    .shapes
                    .iter()
                    .find_map(|item| match &item.shape {
                        Shape::Text(t) if t.galley.text() == label => {
                            Some(t.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .expect("numeric profile row label")
            };
            let title = find(name);
            let menu = find("•••");
            assert!(title.right() < menu.left());
            assert!(menu.center().y >= title.top() - 4.);
            assert!(menu.center().y <= title.bottom() + 4.);
            assert!(menu.right() <= width);
        }
    }

    #[test]
    fn threshold_drag_saves_once_on_release_and_preview_keeps_the_device_value() {
        let ctx = Context::default();
        let p = &PRODUCTS[&0xaa];
        let c = Control::Threshold(0xff);
        let key = setting_key(c);
        let mut edit = Value::Threshold(77);
        let mut profiles = crate::product::Profiles::default();
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let start = pos2(86., 36.);
        let end = pos2(8., 36.);
        for (events, expected) in [
            (vec![], false),
            (vec![Event::PointerMoved(start), button(start, true)], false),
            (vec![Event::PointerMoved(end)], false),
            (vec![button(end, false)], true),
            (vec![], false),
        ] {
            let mut committed = false;
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(310., 100.))),
                    ..Default::default()
                },
                |ui| {
                    let before = edit;
                    value_editor(
                        ui,
                        p.pid,
                        c,
                        &mut edit,
                        &mut StageOptions::default(),
                        EditorOptions::default(),
                    );
                    committed |= finished_edit(ui, ui.id().with("live"), Some(before), Some(edit));
                },
            );
            assert_eq!(committed, expected);
            if committed {
                save_setting(
                    &mut profiles,
                    "Default".into(),
                    p.pid,
                    key.clone(),
                    edit,
                    StageOptions::default(),
                );
            }
        }
        let saved = editor_settings(&profiles, p);
        assert_eq!(saved[&key], Value::Threshold(13));
        assert_eq!(editor_settings(&profiles, &PRODUCTS[&0xab]), saved);
        assert_eq!(
            threshold_status(p.pid, Some(77), Some(saved[&key])),
            "On device 30% · Saved in this profile 5%"
        );
        let mut browser = Browser::default();
        browser.select(p.pid);
        browser.received(p.pid, Ok(vec![(c, Ok(Value::Threshold(77)))]));
        browser.display_profile(p.pid, "Default", true, &saved);
        assert_eq!(
            browser.readings,
            [(c, Ok(Value::Threshold(77)), Some(edit))]
        );
        browser.display_profile(p.pid, "Other", true, &Default::default());
        assert_eq!(
            browser.readings,
            [(c, Ok(Value::Threshold(77)), Some(Value::Threshold(77)))]
        );
    }

    #[test]
    fn a_polling_rate_highlight_does_not_count_as_an_explicit_click() {
        let ctx = Context::default();
        let pid = 0xaa;
        let control = *PRODUCTS[&pid]
            .controls
            .iter()
            .find(|c| c.label() == "Polling")
            .unwrap();
        let mut rate = 500;
        let mut draw = |events, expected| {
            let mut clicked = false;
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 130.))),
                    ..Default::default()
                },
                |ui| {
                    clicked |= polling_editor(ui, pid, control, &mut rate, 1000);
                },
            );
            assert_eq!(clicked, expected);
            frame
        };
        let pos = draw(vec![], false)
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == "500" => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap();
        let click = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        draw(vec![Event::PointerMoved(pos), click(true)], false);
        draw(vec![click(false)], true);
        draw(vec![], false);
        assert_eq!(rate, 500);
    }

    #[test]
    fn older_profiles_fill_only_missing_device_wide_power_settings() {
        use crate::product::Profiles;
        let p = &PRODUCTS[&0xaa];
        let receiver = &PRODUCTS[&0xab];
        let mut profiles = Profiles::default();
        let threshold = "Low battery threshold";
        let sleep = "Sleep after inactivity";
        let wired = std::collections::BTreeMap::from([
            (threshold.into(), Value::Threshold(77)),
            (sleep.into(), Value::Sleep(120)),
            ("Polling".into(), Value::Polling(500)),
            ("Smart-Reel".into(), Value::Toggle(true)),
        ]);
        let radio = std::collections::BTreeMap::from([
            (threshold.into(), Value::Threshold(64)),
            ("Polling".into(), Value::Polling(1000)),
        ]);
        profiles.settings.insert(
            profiles.selected.clone(),
            [(p.pid, wired.clone()), (receiver.pid, radio)].into(),
        );
        let original = profiles.clone();
        let saved = editor_settings(&profiles, receiver);
        assert_eq!(saved[threshold], Value::Threshold(64));
        assert_eq!(saved[sleep], Value::Sleep(120));
        assert_eq!(saved["Polling"], Value::Polling(1000));
        assert!(!saved.contains_key("Smart-Reel"));
        for id in [0xac, 0xcc] {
            // Bluetooth and a different mouse
            assert!(editor_settings(&profiles, &PRODUCTS[&id]).is_empty());
        }
        assert_eq!(profiles, original);
        for (k, v) in [
            (threshold, Value::Threshold(39)),
            (sleep, Value::Sleep(300)),
            ("Polling", Value::Polling(125)),
        ] {
            save_setting(
                &mut profiles,
                "Default".into(),
                receiver.pid,
                k.into(),
                v,
                StageOptions::default(),
            );
        }
        for (id, hz) in [(p.pid, 500), (receiver.pid, 125)] {
            let settings = &profiles.settings["Default"][&id];
            assert_eq!(settings[threshold], Value::Threshold(39));
            assert_eq!(settings[sleep], Value::Sleep(300));
            assert_eq!(settings["Polling"], Value::Polling(hz));
        }
        assert_eq!(profiles.settings["Default"].len(), 2);
        profiles.selected = "Other".into();
        assert!(editor_settings(&profiles, p).is_empty());
    }

    #[test]
    fn preview_uses_saved_fields_before_or_after_the_hardware_reply() {
        let pid = 0xc4;
        let c = Control::Rotation;
        let placed = Value::Rotation(true, -13);
        let actual = Value::Rotation(true, 9);
        let map = std::collections::BTreeMap::from([(setting_key(c), placed)]);
        for first in [true, false] {
            let mut browser = Browser::default();
            browser.select(pid);
            if first {
                browser.display_profile(pid, "B", true, &map);
            }
            browser.received(pid, Ok(vec![(c, Ok(actual))]));
            browser.display_profile(pid, "B", true, &map);
            assert_eq!(browser.readings, [(c, Ok(actual), Some(placed))]);
            let intermediate = Value::Rotation(true, -7);
            browser.readings[0].2 = Some(intermediate);
            browser.display_profile(pid, "B", true, &map);
            assert_eq!(browser.readings[0].2, Some(intermediate));
            browser.display_profile(pid, "B", false, &map);
            assert_eq!(browser.readings, [(c, Ok(actual), Some(actual))]);
            browser.display_profile(pid, "C", true, &Default::default());
            assert_eq!(browser.readings[0].2, Some(actual));
        }
    }

    #[test]
    fn localized_catalog_terms_follow_the_current_language_without_replacing_product_names() {
        let p = &PRODUCTS[&0x0046];
        let name = p.name;
        let browser = Browser::default();
        for &lang in Language::ALL {
            lang.labels(|| {
                assert!(
                    browser.matches_catalog(p, &crate::i18n::search_key(tr("Sensitivity Matcher")))
                );
                for key in ["sensitivity matcher", "0046", "mamba"] {
                    assert!(browser.matches_catalog(p, key));
                }
                assert_eq!(p.name, name);
            });
        }
        Language::German
            .labels(|| assert!(browser.matches_catalog(p, "empfindlichkeit abgleichen")));
        Language::English
            .labels(|| assert!(!browser.matches_catalog(p, "empfindlichkeit abgleichen")));
    }

    #[test]
    fn catalog_translates_complete_control_names_before_joining_them() {
        for &language in Language::ALL {
            language.labels(|| {
                for p in PRODUCTS.values() {
                    let summary = support_text(p);
                    for label in p.support_labels() {
                        let name = label.strip_suffix(" (read only)").unwrap_or(&label);
                        assert!(
                            summary.contains(tr(name)),
                            "{language:?} {:04X} {name} · {summary}",
                            p.pid
                        );
                    }
                }
            });
        }
    }

    #[test]
    fn all_catalog_titles_and_summaries_fit_the_space_before_the_connection_id() {
        let context = Context::default();
        style::configure(&context);
        let browser = Browser::default();
        crate::ui::offscreen_frame(&context, RawInput::default(), |ui| {
            for p in PRODUCTS.values() {
                let summary = browser.summary(p);
                for (label, size) in [(p.name, 14.), (summary.as_str(), 12.)] {
                    for w in [295., 365., 430.] {
                        let g = input_line(ui, label, size, w, INK);
                        assert!(
                            g.rows.len() <= 1 && g.size().x <= w + 1.,
                            "{} at {w} ({:?})",
                            p.name,
                            g.size()
                        );
                        assert_eq!(g.text(), label);
                    }
                }
            }
        });
    }

    #[test]
    fn nonstandard_idle_values_stay_visible_without_changing_the_timer() {
        let warning = "If you change this timer, UnSynapsed can’t restore the exact value shown.";
        for (seconds, label) in [(10_800, "Device reading · 180 min"), (125, "2 min 5 sec")] {
            let ctx = Context::default();
            let mut value = Value::Sleep(seconds);
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(320.);
                value_editor(
                    ui,
                    0x3f,
                    Control::Sleep(0xff),
                    &mut value,
                    &mut StageOptions::default(),
                    EditorOptions::default(),
                );
            });
            assert_eq!(value, Value::Sleep(seconds));
            assert!(!savable(0x3f, Control::Sleep(0xff), value));
            let out_of_range = output.shapes.iter().any(|s| {
                matches!(&s.shape, Shape::Text(t) if t.galley.text().contains("actual sleep time is unknown"))
            });
            assert_eq!(out_of_range, seconds == 10_800);
            for text in [label, warning, "1 min", "15 min"] {
                assert!(
                    output
                        .shapes
                        .iter()
                        .any(|s| { matches!(&s.shape, Shape::Text(t) if t.galley.text() == text) }),
                    "{text}"
                );
            }
        }
        for p in PRODUCTS.values() {
            for &c in &p.controls {
                if matches!(c, Control::Sleep(_)) {
                    for seconds in [30, 60, 125, 300, 900, 10_800] {
                        let value = Value::Sleep(seconds);
                        assert_eq!(
                            savable(p.pid, c, value),
                            crate::catalog::saved::compatible(p.pid, value, value, c),
                            "{:04X} {seconds}",
                            p.pid
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn catalog_live_baselines_never_change_while_rendering() {
        let ctx = Context::default();
        let motors = PRODUCTS[&0xa4c]
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::Gamepad(s) if s.group() == "Haptic Intensity"))
            .unwrap();
        let mut dpi = [[700; 2]; 5];
        dpi[0] = [800; 2];
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            for (pid, c, old) in [
                (0x570, Control::SilenceTimeout, Value::Sleep(915)),
                (0x46, Control::Threshold(31), Value::Threshold(7)),
                (0xa4c, motors, Value::Motors([0, 2, 5, 6])),
                (0x567, Control::HapticGain, Value::Monitor(0)),
                (
                    0xf45,
                    Control::HapticZone(crate::catalog::freyja::Zone::LeftLeg),
                    Value::Monitor(7),
                ),
                (
                    0xa7,
                    Control::Stages { tx: 31, max: 30000 },
                    Value::Stages {
                        active: 1,
                        count: 1,
                        dpi,
                    },
                ),
            ] {
                ui.push_id(pid, |ui| {
                    let mut edit = old;
                    value_editor(
                        ui,
                        pid,
                        c,
                        &mut edit,
                        &mut StageOptions::default(),
                        EditorOptions {
                            rate_limit: u16::MAX,
                            ..Default::default()
                        },
                    );
                    assert_eq!(edit, old);
                });
            }
        });
    }

    #[test]
    fn catalog_drag_commits_once_and_only_for_the_edited_control() {
        let ctx = Context::default();
        let point = pos2(120., 40.);
        let event = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let frame = |events, key: u16, old, edit, enabled: bool| {
            let mut request = false;
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    if !enabled {
                        ui.disable();
                    }
                    request = finished_edit(
                        ui,
                        ui.id().with(key),
                        Some(Value::Brightness(old)),
                        Some(Value::Brightness(edit)),
                    );
                },
            );
            request
        };
        // No input, unrelated read, or preview.
        assert!(!frame(vec![], 4, 10, 20, true));
        assert!(!frame(vec![event(true)], 4, 20, 40, true));
        assert!(!frame(vec![Event::PointerMoved(point)], 4, 40, 60, true));
        assert!(frame(vec![event(false)], 4, 60, 60, true));
        assert!(!frame(vec![], 4, 60, 60, true));
        // Drag back to the original level, change editor, or become busy.
        assert!(!frame(vec![event(true)], 4, 60, 30, true));
        assert!(!frame(vec![event(false)], 4, 30, 60, true));
        assert!(!frame(vec![event(true)], 4, 60, 30, true));
        assert!(!frame(vec![event(false)], 5, 30, 30, true));
        assert!(!frame(vec![], 4, 30, 30, true));
        assert!(!frame(vec![event(true)], 4, 30, 50, true));
        assert!(!frame(vec![event(false)], 4, 50, 50, false));
        assert!(frame(vec![event(true), event(false)], 4, 50, 70, true));
    }

    #[test]
    fn stage_edit_keeps_the_selected_dpi_in_sync_without_hiding_independent_values() {
        let pid = 0xa7;
        let stage = |active| Value::Stages {
            active,
            count: 2,
            dpi: [[800; 2], [2600; 2], [0; 2], [0; 2], [0; 2]],
        };
        let single = Value::Dpi(800, 800);
        let mut profiles = crate::product::Profiles::default();
        let mut browser = Browser::default();
        let p = &PRODUCTS[&pid];
        let control = |key: &str| {
            p.controls
                .iter()
                .copied()
                .find(|c| c.label() == key)
                .unwrap()
        };
        for (key, v) in [("DPI", single), ("DPI stages", stage(1))] {
            save_setting(
                &mut profiles,
                "Default".into(),
                pid,
                key.into(),
                v,
                StageOptions::default(),
            );
            browser.readings.push((control(key), Ok(v), Some(v)));
        }
        let settings = editor_settings(&profiles, p);
        assert!(browser.integrated_stages(pid, &settings));
        browser.readings[0].1 = Ok(Value::Dpi(400, 400));
        assert!(!browser.integrated_stages(pid, &settings));
        browser.readings[0].1 = Ok(single);
        browser.readings[1].1 = Err("Unavailable".into());
        assert!(!browser.integrated_stages(pid, &settings));
        browser.readings.clear();
        save_setting(
            &mut profiles,
            "Default".into(),
            pid,
            "DPI stages".into(),
            stage(2),
            StageOptions::default(),
        );
        let settings = editor_settings(&profiles, p);
        assert_eq!(settings["DPI"], Value::Dpi(2600, 2600));
        assert!(browser.integrated_stages(pid, &settings));
        save_setting(
            &mut profiles,
            "Default".into(),
            pid,
            "DPI".into(),
            single,
            StageOptions::default(),
        );
        assert!(!browser.integrated_stages(pid, &editor_settings(&profiles, p)));
    }

    #[test]
    fn inactive_local_stage_drag_saves_once_at_release() {
        let ctx = Context::default();
        let frame = |pressed: bool, x, y| {
            let mut saved = false;
            let opt = |v| StageOptions {
                local: vec![[800; 2], [v; 2]],
                ..Default::default()
            };
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events: vec![Event::PointerButton {
                        pos: pos2(130., 30.),
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::default(),
                    }],
                    ..Default::default()
                },
                |ui| {
                    saved = options_changed(ui, &opt(x), &opt(y));
                },
            );
            saved
        };
        assert!(!frame(true, 1000, 1800));
        assert!(frame(false, 1800, 1800));
        assert!(!frame(false, 1800, 1800));
    }

    #[test]
    fn legacy_model_values_are_available_without_overriding_the_connection() {
        let p = &PRODUCTS[&0xd03];
        let mut profiles = crate::product::Profiles::default();
        let key = |label| preference_key("Setting", "Audio Monitoring", label);
        let saved = profiles.preferences.entry("Default".into()).or_default();
        saved.insert(key("HDMI"), Preference::Number(71));
        saved.insert(key("PC"), Preference::Number(101));
        let original = profiles.clone();
        let settings = editor_settings(&profiles, p);
        assert_eq!(settings.len(), 1);
        assert_eq!(settings["HDMI"], Value::Monitor(71));
        assert_eq!(profiles, original);
        profiles
            .settings
            .entry("Default".into())
            .or_default()
            .entry(p.pid)
            .or_default()
            .insert("HDMI".into(), Value::Monitor(18));
        assert_eq!(editor_settings(&profiles, p)["HDMI"], Value::Monitor(18));
    }

    #[test]
    fn catalog_ids_distinguish_bluetooth_and_non_razer_transports() {
        assert_eq!(PRODUCTS[&0x30a].connection_id(), "USB 26CE:01A2");
        let browser = Browser::default();
        for (pid, id) in [
            (0x1400, "RZR1400 · HDMI"),
            (0x1406, "RZR1406 · DisplayPort"),
        ] {
            let summary = browser.summary(&PRODUCTS[&pid]);
            assert!(summary.contains(id) && !summary.contains("1532"));
        }
        assert_eq!(PRODUCTS[&0x2a8].connection_id(), "Catalog ID 02A8");
        assert_eq!(PRODUCTS[&0x576].connection_id(), "USB 1532:0576");
        let shared = &PRODUCTS[&0xa65];
        assert_eq!(shared.variant, "Shared");
        assert!(!shared.bluetooth && !shared.has_controls() && !shared.can_write());
        assert_eq!(browser.connection_info(shared), "Bluetooth 0A65");
        assert_eq!(
            browser.connection_choice(shared, "Primary"),
            "Bluetooth 0A65"
        );
        assert_eq!(browser.connection_label(shared), "Bluetooth");
        for pid in [0x575, 0x566, 0x562, 0xf36] {
            let p = &PRODUCTS[&pid];
            assert!(p.bluetooth);
            assert_eq!(p.connection_id(), format!("Bluetooth {pid:04X}"));
        }
    }

    #[test]
    fn copying_a_live_threshold_preserves_its_percent_and_exports_a_valid_setting() {
        let pid = 0xab;
        let control = Control::Threshold(0xff);
        let mut profiles = crate::product::Profiles::default();
        let key = setting_key(control);
        // 13 and 14 both mean 5%. A 6% reading cannot be represented on
        // the 5% grid without changing the user's expressed percentage.
        assert!(savable(pid, control, Value::Threshold(14)));
        assert!(!savable(pid, control, Value::Threshold(16)));
        for raw in [14, 16] {
            save_setting(
                &mut profiles,
                "Default".into(),
                pid,
                key.clone(),
                Value::Threshold(raw),
                StageOptions::default(),
            );
        }
        let saved = editor_settings(&profiles, &PRODUCTS[&pid])[&key];
        assert_eq!(saved, Value::Threshold(13));
        assert!(crate::catalog::saved::accepts(pid, &key, saved));
        assert_eq!(
            threshold_status(pid, Some(14), Some(saved)),
            "On device and in this profile · 5%"
        );
    }

    #[test]
    fn wired_polling_refresh_preserves_the_saved_rate_and_offers_a_single_restore() {
        let pid = 0xaa;
        let ctx = Context::default();
        style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.hardware.select(pid);
        app.hardware.connected = vec![pid];
        app.switching.observed.insert(pid, 1);
        app.switching
            .identities
            .insert(pid, crate::model::Slot::named(1, "Default"));
        let c = *PRODUCTS[&pid]
            .controls
            .iter()
            .find(|c| matches!(c, Control::ProfilePolling(_)))
            .unwrap();
        let profiles = app.library.products.entry(pid).or_default();
        let rates = [(pid, 500), (0xab, 1000)]
            .into_iter()
            .map(|(id, hz)| (id, [("Polling".into(), Value::Polling(hz))].into()))
            .collect();
        profiles.settings.insert(profiles.selected.clone(), rates);
        let before = app.library.clone();
        for hz in [500, 1000, 500] {
            app.hardware
                .received(pid, Ok(vec![(c, Ok(Value::Polling(hz)))]));
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.product_controls(ui, pid, Some(("Performance", "Polling Rate")));
            });
            let labels = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            for label in [
                "On device · 1000 Hz",
                "Saved in this profile · 500 Hz",
                "Apply saved 500 Hz",
            ] {
                assert_eq!(labels.contains(&label), hz == 1000, "{labels:?}");
            }
            assert_eq!(app.library, before);
            assert!(!app.writes.in_progress() && app.pending.is_none());
        }
    }

    #[test]
    fn deathadder_polling_editor_tracks_verified_receiver_firmware_and_profile() {
        use crate::{catalog::polling, pairing::HYPERPOLLING};
        let pid = 0xb7;
        let ctx = Context::default();
        style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.hardware.select(pid);
        app.hardware.connected = vec![pid];
        let bundled = *PRODUCTS[&pid]
            .controls
            .iter()
            .find(|c| c.label() == "Polling")
            .unwrap();
        let fast = |v| polling::paired_mouse(pid, HYPERPOLLING, false, Some(v)).unwrap();
        let full = fast([2, 0, 2, 0]);
        let eight = Some(Value::Polling(8000));
        assert_eq!(unavailable_rate(pid, bundled, eight, u16::MAX), Some(8000));
        assert_eq!(unavailable_rate(pid, full, eight, 1000), Some(8000));
        assert_eq!(unavailable_rate(pid, full, eight, u16::MAX), None);
        assert_eq!(
            unavailable_rate(pid, bundled, Some(Value::Polling(333)), u16::MAX),
            None
        );
        let mut stored = full;
        if let Control::FastPolling { query, .. } = &mut stored {
            *query = polling::Query::Profile {
                slot: 1,
                receiver: Some((HYPERPOLLING, false)),
            };
        }
        for (control, n, current, caption) in [
            (bundled, 3, 1000, "bundled receiver"),
            (fast([2, 0, 1, 0]), 5, 1000, "2.0.2.0"),
            (fast([0; 4]), 5, 8000, "On device · 8000 Hz"),
            (full, 6, 1000, ""),
            (stored, 6, 1000, "onboard profile 1"),
        ] {
            if control != bundled {
                app.hardware.radios.insert(pid, HYPERPOLLING);
            }
            let expected = &[125, 500, 1000, 2000, 4000, 8000][..n];
            // Verify the transport's supported rates independently of the
            // visible choices at each scale.
            assert_eq!(control.rates_for(pid), expected);
            assert!(app.hardware.rate_limit(pid) >= *expected.last().unwrap());
            app.hardware
                .received(pid, Ok(vec![(control, Ok(Value::Polling(current)))]));
            for (width, scale) in [(295., 1.5), (540., 1.)] {
                let mut input = RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., width, 320.)),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let frame = crate::ui::offscreen_frame(&ctx, input, |ui| {
                    app.product_controls(ui, pid, Some(("Performance", "Polling Rate")));
                });
                let labels: Vec<_> = frame
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) => Some(t.galley.text()),
                        _ => None,
                    })
                    .collect();
                let rates: Vec<_> = labels
                    .iter()
                    .filter_map(|s| s.parse::<u16>().ok())
                    .collect();
                assert_eq!(rates, expected, "{labels:?}");
                assert!(
                    caption.is_empty() || labels.iter().any(|s| s.contains(caption)),
                    "{labels:?}"
                );
                assert!(!app.writes.in_progress() && app.pending.is_none());
            }
        }
    }

    #[test]
    fn shared_naga_polling_proof_expires_on_a_different_keyboard_or_failed_read() {
        use unsynapsed_engine::{pairing::Inventory, simulation};
        let mut app = App::workspace(&Context::default());
        app.pid = DOCK;
        app.online = true;
        app.hardware.shared_dock = true;
        app.snap.shared_2k_peer = Some(0x290);
        assert_eq!(app.mouse_rates().last(), Some(&1000));
        for (peer, limit) in [(0x90, 2000), (0x5c, 1000), (0x90, 2000)] {
            let mut dock = simulation::dock([2, 1, 0, 0xe8, 0, 2, peer]);
            app.hardware
                .receiver_slots
                .insert(DOCK, Inventory::read(&mut dock).unwrap());
            assert_eq!(app.mouse_rates().last(), Some(&limit));
        }
        app.snap.update_polling(None);
        assert_eq!(app.mouse_rates().last(), Some(&1000));
    }

    #[test]
    fn shared_basilisk_polling_only_offers_two_khz_after_live_discovery() {
        use crate::catalog::polling;
        let pid = 0xe3;
        let ctx = Context::default();
        style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.hardware.select(pid);
        app.hardware.connected = vec![pid, DOCK];
        app.hardware.radios.insert(pid, DOCK);
        app.hardware.shared_dock = true;
        assert_eq!(app.hardware.rate_limit(pid), 1000);
        for (shared, version, limit) in [
            (false, Some([1, 0, 12, 0]), 1000),
            (true, Some([1, 0, 11, 0]), 1000),
            (true, None, 1000),
            (true, Some([1, 0, 12, 0]), 2000),
        ] {
            let control = polling::paired_mouse(pid, DOCK, shared, version).unwrap();
            app.hardware
                .received(pid, Ok(vec![(control, Ok(Value::Polling(1000)))]));
            assert_eq!(app.hardware.rate_limit(pid), limit);
            assert_eq!(app.hardware.rate_limit(DOCK), 1000);
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.product_controls(ui, pid, Some(("Performance", "Polling Rate")));
            });
            let rates = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => t.galley.text().parse::<u16>().ok(),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                rates,
                if limit == 2000 {
                    &[125, 500, 1000, 2000][..]
                } else {
                    &[125, 500, 1000][..]
                }
            );
            assert!(!app.writes.in_progress() && app.pending.is_none());
            app.hardware
                .received(pid, Ok(vec![(control, Err("read failed".into()))]));
            assert_eq!(app.hardware.rate_limit(pid), 1000);
        }
    }

    #[test]
    fn controller_polling_uses_the_shared_rate_row_without_inventing_steps() {
        let ctx = Context::default();
        style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        for (pid, expected) in [
            (0xa45, &[250, 1000][..]),
            (0x1025, &[250, 500, 1000, 2000][..]),
            (0x1027, &[250, 500][..]),
        ] {
            let p = &PRODUCTS[&pid];
            let c = p
                .controls
                .iter()
                .copied()
                .find(|c| c.polling_control())
                .unwrap();
            app.hardware.select(pid);
            app.hardware.connected = vec![pid];
            app.hardware
                .received(pid, Ok(vec![(c, Ok(Value::Polling(expected[0])))]));
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(540., 300.))),
                    ..Default::default()
                },
                |ui| app.product_controls(ui, pid, Some((c.tab_for(pid), "Polling Rate"))),
            );
            let rates = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => t.galley.text().parse::<u16>().ok(),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(rates.as_slice(), expected, "{pid:04x}");
            assert!(app.pending.is_none());
        }
    }

    #[test]
    fn mouse_rates_follow_the_current_receiver_even_when_the_mouse_id_is_unchanged() {
        use crate::{
            model::{DOCK, DONGLE, WIRED},
            pairing::{DOCK_PRO, HYPERPOLLING},
        };
        let mut browser = Browser::default();
        assert_eq!(browser.mouse_rates(DONGLE), &[125, 500, 1000]);
        for receiver in [DOCK_PRO, HYPERPOLLING] {
            browser.radios.insert(DONGLE, receiver);
            assert_eq!(
                browser.mouse_rates(DONGLE),
                &[125, 500, 1000, 2000, 4000, 8000]
            );
            assert_eq!(browser.mouse_rates(WIRED), &[125, 500, 1000]);
        }
        browser.radios.insert(DONGLE, 0xcf);
        assert_eq!(browser.mouse_rates(DONGLE), &[125, 500, 1000]);
        browser.radios.clear();
        assert_eq!(browser.mouse_rates(DONGLE), &[125, 500, 1000]);
        assert_eq!(browser.mouse_rates(DOCK).last(), Some(&8000));
        browser.shared_dock = true;
        assert_eq!(browser.mouse_rates(DOCK).last(), Some(&1000));
    }

    fn simulated_scans(
        app: &mut App,
    ) -> impl Fn(&mut App, Result<crate::worker::Inventory, String>) + use<> {
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        move |app, result| {
            script.deliver(None, Reply::Products(result, false));
            app.replies();
        }
    }

    fn scan_labels(app: &mut App, ctx: &Context, events: Vec<Event>) -> Vec<(String, Pos2)> {
        let frame = offscreen_frame(
            ctx,
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420., 650.))),
                ..Default::default()
            },
            |ui| app.connected_devices(ui),
        );
        frame
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5)),
                _ => None,
            })
            .collect()
    }

    fn click_scan(app: &mut App, ctx: &Context, label: &str) {
        let (_, pos) = scan_labels(app, ctx, vec![])
            .into_iter()
            .find(|(text, _)| text == tr(label))
            .expect("scan button");
        let click = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        scan_labels(app, ctx, vec![Event::PointerMoved(pos), click(true)]);
        scan_labels(app, ctx, vec![click(false)]);
    }

    #[test]
    fn paired_scan_finishes_when_the_same_list_comes_back() {
        use crate::{catalog::units::Unit, worker::Inventory};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        let scan = Inventory {
            units: vec![Unit::paired(0x00e9, b"peer")],
            ..Default::default()
        };
        for _ in 0..2 {
            click_scan(&mut app, &ctx, "Scan paired Bluetooth");
            let Some((id, Job::ScanBluetooth, _)) = script.next_request() else {
                panic!("Expected the paired scan");
            };
            script.deliver(None, Reply::Products(Ok(scan.clone()), false));
            app.replies();
            let checking = |app: &mut App| {
                scan_labels(app, &ctx, vec![])
                    .iter()
                    .any(|(text, _)| text == tr("Checking paired Bluetooth devices…"))
            };
            assert!(checking(&mut app));
            script.deliver(Some(id), Reply::Products(Ok(scan.clone()), true));
            app.replies();
            assert!(!checking(&mut app));
            assert_ne!(app.msg, "Waiting for device…");
        }
    }

    #[test]
    fn paired_scan_error_survives_unrelated_completions_and_usb_refresh() {
        use crate::worker::Inventory;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        let reason =
            "No supported paired Bluetooth device found. Connect it in Windows and scan again";
        let count = |app: &mut App| {
            scan_labels(app, &ctx, vec![])
                .iter()
                .filter(|(text, _)| *text == notice(reason))
                .count()
        };
        click_scan(&mut app, &ctx, "Scan paired Bluetooth");
        let (id, _, _) = script.next_request().unwrap();
        script.deliver(Some(id), Reply::Error(reason.into()));
        app.replies();
        assert_eq!(count(&mut app), 1);
        script.deliver(
            None,
            Reply::Products(
                Ok(Inventory {
                    usb: vec![0xb7],
                    ..Default::default()
                }),
                false,
            ),
        );
        app.replies();
        assert_eq!(count(&mut app), 1);
        app.send(Job::Inspect(0xb7));
        let Some((other, Job::Inspect(0xb7), _)) = script.next_request() else {
            panic!("Expected an unrelated request");
        };
        script.deliver(
            Some(other),
            Reply::Error("Device connection changed".into()),
        );
        app.replies();
        assert_eq!(count(&mut app), 1);
        click_scan(&mut app, &ctx, "Rescan USB");
        let Some((usb, Job::Discover, _)) = script.next_request() else {
            panic!("Expected USB refresh");
        };
        assert_eq!(count(&mut app), 1);
        script.deliver(
            Some(usb),
            Reply::Products(
                Ok(Inventory {
                    usb: vec![0xb7],
                    ..Default::default()
                }),
                true,
            ),
        );
        app.replies();
        assert_eq!(count(&mut app), 1);
        assert_ne!(app.hardware.message, "Checking USB devices…");
        for &language in Language::ALL {
            language.labels(|| assert_eq!(count(&mut app), 1, "{language:?}"));
        }
        click_scan(&mut app, &ctx, "Scan paired Bluetooth");
        let (retry, _, _) = script.next_request().unwrap();
        assert_eq!(count(&mut app), 0);
        script.deliver(Some(retry), Reply::Products(Ok(Inventory::default()), true));
        app.replies();
        assert_eq!(count(&mut app), 0);
    }

    #[test]
    fn paired_inventory_error_keeps_its_detail_and_worker_shutdown_ends_progress() {
        use crate::worker::Inventory;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        let reason = "No supported paired Bluetooth device found. Connect it in system settings and scan again.";
        let count = |app: &mut App| {
            scan_labels(app, &ctx, vec![])
                .iter()
                .filter(|(text, _)| *text == notice(reason))
                .count()
        };
        click_scan(&mut app, &ctx, "Scan paired Bluetooth");
        let (id, _, _) = script.next_request().unwrap();
        script.deliver(Some(id), Reply::Products(Err(reason.into()), true));
        app.replies();
        assert_eq!(count(&mut app), 1);
        script.deliver(None, Reply::Products(Ok(Inventory::default()), false));
        app.replies();
        assert_eq!(count(&mut app), 1);
        click_scan(&mut app, &ctx, "Scan paired Bluetooth");
        assert!(app.devices.paired_scan.is_some());
        assert_eq!(count(&mut app), 0);
        let (retry, _, _) = script.next_request().unwrap();
        script.deliver(Some(retry), Reply::Products(Ok(Inventory::default()), true));
        app.replies();
        assert_eq!(count(&mut app), 0);
        click_scan(&mut app, &ctx, "Scan paired Bluetooth");
        assert!(app.devices.paired_scan.is_some());
        drop(script);
        app.replies();
        assert!(app.stopped && app.devices.paired_scan.is_none());
        assert!(
            !scan_labels(&mut app, &ctx, vec![])
                .iter()
                .any(|(text, _)| text == tr("Checking paired Bluetooth devices…"))
        );
    }

    #[test]
    fn failed_inventory_keeps_the_slot_baseline_for_the_same_mouse_only() {
        use crate::{catalog::units::Unit, worker::Inventory};
        let mut app = App::workspace(&Context::default());
        let observe = simulated_scans(&mut app);
        let pid = 0x8f;
        let scan = |arrival| Inventory {
            usb: vec![pid],
            arrivals: [(pid, Unit::new(pid, b"mouse", arrival))].into(),
            ..Default::default()
        };
        observe(&mut app, Ok(scan(1)));
        app.catalog_slot(pid, 1, Some(Slot::named(1, "Default")));
        app.switching.local.insert(pid, "Local".into());
        observe(&mut app, Err("Scan failed".into()));
        assert!(app.active_catalog_slot(pid).is_none());
        observe(&mut app, Ok(scan(1)));
        assert_eq!(app.active_catalog_slot(pid), Some(1));
        assert!(app.switching.local.contains_key(&pid));
        app.catalog_slot(pid, 2, Some(Slot::named(2, "Work")));
        assert!(!app.switching.local.contains_key(&pid));
        app.switching.local.insert(pid, "Local".into());
        observe(&mut app, Err("Scan failed".into()));
        observe(&mut app, Ok(scan(2)));
        assert!(!app.switching.local.contains_key(&pid));
        assert!(!app.switching.identities.contains_key(&pid));
        assert!(app.active_catalog_slot(pid).is_none());
    }

    #[test]
    fn failed_inventory_does_not_hide_a_replaced_dock_from_the_open_editor() {
        use crate::{catalog::units::Unit, worker::Inventory};
        let mut app = App::workspace(&Context::default());
        let observe = simulated_scans(&mut app);
        let scan = |arrival| Inventory {
            usb: vec![DOCK],
            arrivals: [(DOCK, Unit::new(DOCK, b"dock", arrival))].into(),
            paired_routes: [DOCK].into(),
            battery: [(DOCK, (80, crate::catalog::Charge::Known(false)))].into(),
            ..Default::default()
        };
        observe(&mut app, Ok(scan(1)));
        assert_eq!(app.hardware.arriving.take(), Some(DOCK));
        app.online = true;
        app.pid = DOCK;
        app.confirmation = Some(Job::Apply(Section::Wheel, Box::default(), vec![]));
        for arrival in [1, 2] {
            for _ in 0..2 {
                observe(&mut app, Err("Scan failed".into()));
                assert!(!app.ready());
                app.resolve_confirmation(true);
                assert!(app.confirmation.is_some() && app.pending.is_none());
                assert!(app.hardware.connected_models().is_empty());
                assert!(app.hardware.editor_route().is_none());
            }
            observe(&mut app, Ok(scan(arrival)));
            assert_eq!(app.online, arrival == 1);
            assert_eq!(app.ready(), arrival == 1);
            assert_eq!(app.confirmation.is_some(), arrival == 1);
            assert_eq!(app.hardware.arriving, (arrival == 2).then_some(DOCK));
            assert!(app.pending.is_none());
        }
    }

    #[test]
    fn failed_inventory_preserves_the_receiver_comparison_only_until_recovery() {
        use crate::{catalog::units::Unit, worker::Inventory};
        let mut browser = Browser::default();
        let mut scan = Inventory {
            usb: vec![DOCK, WIRED],
            arrivals: [
                (DOCK, Unit::new(DOCK, b"dock", 1)),
                (WIRED, Unit::new(WIRED, b"mouse", 1)),
            ]
            .into(),
            radios: [(0xe3, DOCK)].into(),
            ..Default::default()
        };
        browser.refresh(Ok(scan.clone()), false);
        for _ in 0..2 {
            browser.refresh(Err("Scan failed".into()), false);
            assert!(browser.connected.is_empty() && browser.radios.is_empty());
            assert!(browser.lost_connections(&scan).is_empty());
        }
        scan.shared_dock = true;
        scan.radios.insert(0x290, DOCK);
        assert_eq!(browser.lost_connections(&scan), [DOCK, 0xe3]);
        browser.refresh(Ok(scan.clone()), false);
        assert!(browser.lost_connections(&scan).is_empty());
        browser.refresh(Err("Scan failed".into()), false);
        scan.radios.remove(&0x290);
        assert_eq!(browser.lost_connections(&scan), [0x290]);
        browser.refresh(Ok(scan.clone()), false);
        assert!(browser.lost_connections(&scan).is_empty());
    }

    #[test]
    fn sleeping_naga_receiver_stays_visible_without_reopening_the_editor() {
        use crate::{catalog::units::Unit, worker::Inventory};
        for second in [false, true] {
            let mut browser = Browser::default();
            let scan = |awake: bool| {
                let mut receiver = unsynapsed_engine::simulation::receiver(
                    DONGLE,
                    [2, awake.into(), 0, 0xe8, 0, 255, 255],
                );
                let slots = crate::pairing::Inventory::read(&mut receiver).unwrap();
                let mut scan = Inventory {
                    usb: vec![DONGLE],
                    arrivals: [(DONGLE, Unit::new(DONGLE, b"receiver", 1))].into(),
                    receiver_slots: [(DONGLE, slots)].into(),
                    ..Default::default()
                };
                if second {
                    scan.usb.push(0xb7);
                    scan.arrivals.insert(0xb7, Unit::new(0xb7, b"other", 1));
                }
                if awake {
                    scan.battery
                        .insert(DONGLE, (78, crate::catalog::Charge::Known(false)));
                }
                scan
            };
            for _ in 0..3 {
                browser.refresh(Ok(scan(false)), false);
                assert!(browser.connected.contains(&DONGLE));
                assert!(browser.editor_route().is_none() && browser.arriving.is_none());
                browser.refresh(Ok(scan(true)), false);
                assert_eq!(browser.arriving.take(), Some(DONGLE));
                browser.refresh(Ok(scan(true)), false);
                assert!(browser.arriving.is_none());
                assert_eq!(browser.connected.contains(&0xb7), second);
            }
        }
    }

    #[test]
    fn changing_dock_sharing_reopens_the_awake_mouse_once() {
        use crate::{catalog::units::Unit, worker::Inventory};
        let mut b = Browser::default();
        let mut scan = Inventory {
            usb: vec![DOCK, 0xa7],
            arrivals: [(DOCK, Unit::new(DOCK, b"dock", 1))].into(),
            paired_routes: [DOCK].into(),
            battery: [(DOCK, (80, crate::catalog::Charge::Known(false)))].into(),
            ..Default::default()
        };
        b.refresh(Ok(scan.clone()), true);
        assert_eq!(b.arriving.take(), Some(DOCK));
        b.select(0xa7);
        b.received(0xa7, Ok(vec![(Control::Sleep(31), Ok(Value::Sleep(240)))]));
        b.readings[0].2 = Some(Value::Sleep(600));
        for (shared, limit) in [(true, 1000), (false, 8000)] {
            scan.shared_dock = shared;
            assert_eq!(b.lost_connections(&scan), [DOCK]);
            b.refresh(Ok(scan.clone()), false);
            assert_eq!(b.arriving.take(), Some(DOCK));
            assert_eq!(b.mouse_rates(DOCK).last(), Some(&limit));
            assert_eq!(
                b.route_charge(DOCK),
                Some((80, crate::catalog::Charge::Known(false)))
            );
            assert_eq!(b.readings[0].2, Some(Value::Sleep(600)));
            assert!(b.lost_connections(&scan).is_empty());
            b.refresh(Ok(scan.clone()), false);
            assert_eq!(b.arriving, None);
        }
    }

    #[test]
    fn changing_dock_sharing_clears_child_reads_without_reopening_a_wired_mouse() {
        use crate::worker::Inventory;
        let mut b = Browser::default();
        let mut scan = Inventory {
            usb: vec![DOCK, WIRED],
            radios: [(0xa8, DOCK)].into(),
            ..Default::default()
        };
        b.refresh(Ok(scan.clone()), true);
        assert_eq!(b.arriving.take(), Some(WIRED));
        b.select(0xa8);
        b.received(0xa8, Ok(vec![(Control::Sleep(31), Ok(Value::Sleep(240)))]));
        assert!(!b.readings.is_empty());
        scan.shared_dock = true;
        assert_eq!(b.lost_connections(&scan), [DOCK, 0xa8]);
        b.refresh(Ok(scan), false);
        assert!(b.readings.is_empty());
        assert_eq!(b.arriving, None);
    }

    #[test]
    fn failed_discovery_keeps_arrival_comparison_but_no_cached_readings() {
        use crate::{catalog::units::Unit, worker::Inventory};
        let mut b = Browser::default();
        let mut next = Inventory {
            usb: vec![DOCK, WIRED],
            radios: [(0xa8, DOCK)].into(),
            arrivals: [
                (DOCK, Unit::new(DOCK, b"dock", 1)),
                (WIRED, Unit::new(WIRED, b"mouse", 2)),
            ]
            .into(),
            ..Default::default()
        };
        b.refresh(Ok(next.clone()), true);
        assert!(b.lost_connections(&next).is_empty());
        for _ in 0..2 {
            b.refresh(Err("Scan interrupted".into()), false);
            assert!(b.inventory_failed() && b.connected.is_empty() && b.radios.is_empty());
            assert!(b.arriving.is_none() && b.lost_connections(&next).is_empty());
        }
        next.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 3));
        assert_eq!(b.lost_connections(&next), [DOCK, 0xa8]);
        next.arrivals.insert(WIRED, Unit::new(WIRED, b"other", 4));
        assert_eq!(b.lost_connections(&next), [DOCK, WIRED, 0xa8]);
        b.refresh(Ok(next.clone()), false);
        assert!(!b.inventory_failed() && b.lost_connections(&next).is_empty());
        assert_eq!(b.connected, [DOCK, WIRED, 0xa8]);
    }

    #[test]
    fn radio_transport_changes_revoke_only_the_affected_authorization() {
        let previous = Browser {
            connected: vec![0xA8, 0xf1, 0x90],
            radios: [(0xA8, 0xf1)].into(),
            ..Default::default()
        };
        let mut next = crate::worker::Inventory {
            usb: vec![0xf1, 0x90],
            radios: [(0xA8, 0xf1)].into(),
            ..Default::default()
        };
        assert!(previous.lost_connections(&next).is_empty());
        next.radios.insert(0xa8, 0xcf);
        assert_eq!(previous.lost_connections(&next), [0xa8]);
        next.radios.clear();
        next.usb.push(0xa8);
        assert_eq!(previous.lost_connections(&next), [0xa8]);
    }
    #[test]
    fn paired_child_follows_receiver_without_inheriting_a_direct_read() {
        use crate::worker::Inventory;
        let mut b = Browser::default();
        let mut data = Inventory {
            usb: vec![DOCK],
            radios: [(0xa8, DOCK), (0x25c, DOCK)].into(),
            battery: [
                (0xa8, (80, crate::catalog::Charge::Known(false))),
                (0x25c, (66, crate::catalog::Charge::Known(true))),
            ]
            .into(),
            ..Default::default()
        };
        b.refresh(Ok(data.clone()), true);
        assert_eq!(b.connected_models(), [DOCK, 0xa8, 0x25c]);
        assert_eq!(
            b.catalog_charge(0xa8),
            Some((80, crate::catalog::Charge::Known(false)))
        );
        assert_eq!(
            b.catalog_charge(0x25c),
            Some((66, crate::catalog::Charge::Known(true)))
        );
        b.select(0xa8);
        b.received(0xa8, Ok(vec![(Control::Sleep(31), Ok(Value::Sleep(240)))]));
        assert!(!b.readings.is_empty());
        data.usb.push(0xa8);
        data.radios.remove(&0xa8);
        b.refresh(Ok(data), false);
        assert!(b.readings.is_empty());
        assert_eq!(b.connected_models(), [DOCK, 0xa8, 0x25c]);
        b.refresh(Ok(Inventory::default()), false);
        assert!(b.connected_models().is_empty());
        assert_eq!(b.catalog_charge(0xa8), None);
    }
    fn profile_charge(browser: &Browser, model: u16) -> Option<crate::catalog::Battery> {
        browser
            .profile_connection(model)
            .and_then(|pid| browser.catalog_charge(pid))
    }

    #[test]
    fn blackshark_battery_refresh_clears_only_the_failed_connection() {
        let mut browser = Browser::default();
        let (cable, receiver) = (0x57c, 0x57d);
        let battery = Control::Battery(31);
        browser.refresh(
            Ok(crate::worker::Inventory {
                usb: vec![cable, receiver],
                battery: [
                    (cable, (80, crate::catalog::Charge::Known(true))),
                    (receiver, (79, crate::catalog::Charge::Known(false))),
                ]
                .into(),
                ..Default::default()
            }),
            true,
        );
        browser.select(receiver);
        assert_eq!(
            profile_charge(&browser, cable),
            Some((79, crate::catalog::Charge::Known(false)))
        );
        browser.received(receiver, Ok(vec![(battery, Err("Headset asleep".into()))]));
        assert_eq!(profile_charge(&browser, cable), None);
        assert_eq!(
            browser.catalog_charge(cable),
            Some((80, crate::catalog::Charge::Known(true)))
        );
        browser.received(
            receiver,
            Ok(vec![(
                battery,
                Ok(Value::Battery(0, crate::catalog::Charge::Known(true))),
            )]),
        );
        assert_eq!(
            profile_charge(&browser, cable),
            Some((0, crate::catalog::Charge::Known(true)))
        );
    }

    #[test]
    fn a_skipped_bluetooth_battery_is_never_republished_as_a_fresh_sample() {
        use crate::{
            catalog::{Charge, units::Unit},
            worker::Inventory,
        };
        let mut catalog = Browser::default();
        let mut scan = Inventory {
            usb: vec![0xe9, 0xba],
            arrivals: [
                (0xe9, Unit::paired(0xe9, b"mouse")),
                (0xba, Unit::paired(0xba, b"other")),
            ]
            .into(),
            battery: [(0xe9, (37, Charge::Known(false)))].into(),
            ..Default::default()
        };
        catalog.refresh(Ok(scan.clone()), true);
        assert!(catalog.battery_age(0xe9).is_some());
        assert_eq!(
            catalog.catalog_charge(0xe9),
            Some((37, Charge::Known(false)))
        );
        catalog.select(0xe9);
        let battery = Control::BluetoothBattery;
        catalog.received(
            0xe9,
            Ok(vec![(
                battery,
                Err("Battery temporarily unavailable".into()),
            )]),
        );
        assert_eq!(catalog.readings[0].2, None);
        catalog.refresh(Ok(scan.clone()), false);
        let restored = Value::Battery(37, Charge::Known(false));
        assert_eq!(catalog.readings[0], (battery, Ok(restored), Some(restored)));
        scan.battery = [(0xba, (88, Charge::LevelOnly))].into();
        for unit in [b"mouse".as_slice(), b"replacement"] {
            scan.arrivals.insert(0xe9, Unit::paired(0xe9, unit));
            catalog.refresh(Ok(scan.clone()), false);
            assert!(catalog.battery_age(0xe9).is_none());
            assert_eq!(catalog.catalog_charge(0xe9), None);
            assert_eq!(catalog.catalog_charge(0xba), Some((88, Charge::LevelOnly)));
            if unit == b"mouse" {
                assert!(catalog.readings[0].1.is_err());
                assert_eq!(catalog.readings[0].2, None);
            }
        }
    }

    #[test]
    fn periodic_status_does_not_depend_on_the_open_page_or_clear_edits() {
        use crate::worker::Inventory;
        let mut catalog = Browser::default();
        let mut scan = Inventory {
            shared_dock: false,
            usb: vec![0xa7, DOCK],
            paired_routes: [DOCK].into(),
            battery: [(0xa7, (95, crate::catalog::Charge::Known(true)))].into(),
            ..Default::default()
        };
        catalog.refresh(Ok(scan.clone()), true);
        assert_eq!(catalog.connected_models(), vec![0xa7, DOCK, WIRED]);
        assert_eq!(catalog.connected, vec![0xa7, DOCK]);
        assert_eq!(
            profile_charge(&catalog, NAGA_V2),
            Some((95, crate::catalog::Charge::Known(true)))
        );
        catalog.select(DOCK);
        assert_eq!(
            profile_charge(&catalog, NAGA_V2),
            Some((95, crate::catalog::Charge::Known(true)))
        );
        catalog.select(0xa7);
        catalog.received(0xa7, Ok(vec![(Control::Sleep(31), Ok(Value::Sleep(300)))]));
        catalog.readings[0].2 = Some(Value::Sleep(600));
        scan.battery
            .insert(0xa7, (85, crate::catalog::Charge::Known(false)));
        scan.paired_routes.clear();
        catalog.refresh(Ok(scan.clone()), false);
        assert_eq!(
            profile_charge(&catalog, NAGA_V2),
            Some((85, crate::catalog::Charge::Known(false)))
        );
        assert_eq!(catalog.readings[0].2, Some(Value::Sleep(600)));
        assert_eq!(catalog.connected_models(), vec![0xa7, DOCK]);
        scan.paired_routes.insert(DOCK);
        scan.usb = vec![DOCK, DONGLE];
        scan.battery.clear();
        catalog.refresh(Ok(scan), false);
        assert_eq!(catalog.connected_models(), vec![DOCK, DONGLE]);
        assert_eq!(profile_charge(&catalog, NAGA_V2), None);
        catalog.refresh(Err("Unplugged".into()), false);
        assert!(catalog.connected_models().is_empty());
    }
    #[test]
    fn local_usb_profiles_are_findable_without_queuing_a_hardware_read() {
        let mut browser = Browser::default();
        for p in PRODUCTS
            .values()
            .filter(|p| p.variant == "Other" && !p.has_hardware())
        {
            let local = p.can_assign() || crate::catalog::levels::standalone(p.pid);
            assert_eq!(p.has_controls(), local, "{:04X}", p.pid);
            browser.connected = vec![p.pid];
            browser.select(p.pid);
            browser.queue_read(p.pid);
            assert_eq!(browser.queued, None);
            assert_eq!(browser.reading, None);
        }
        // Local USB audio is adjustable without a HID request. Input
        // tests, the unpaired receiver and capture-only IDs have no settings.
        for id in [0x000e, 0x003c, 0x004d, 0x0109, 0x0119, 0x020d, 0x021b] {
            assert!(PRODUCTS[&id].has_controls());
        }
        for id in [0x0021, 0x0031, 0x0033, 0x004a, 0x00fd, 0x0900, 0x0d00] {
            assert!(!PRODUCTS[&id].has_controls());
        }
    }

    #[test]
    fn opening_a_connected_product_queues_one_refresh_and_cancels_on_navigation() {
        let pid = 0xa8;
        let mut browser = Browser::default();
        browser.select(pid);
        browser.queue_read(pid);
        assert_eq!(browser.queued, None);
        browser.connected.push(pid);
        browser.queue_read(pid);
        browser.queue_read(pid);
        assert_eq!(browser.queued, Some(pid));
        browser.started(pid);
        browser.queue_read(pid);
        assert_eq!(browser.queued, None);
        let control = Control::Battery(0x1f);
        browser.received(
            pid,
            Ok(vec![(
                control,
                Ok(Value::Battery(80, crate::catalog::Charge::Known(false))),
            )]),
        );
        assert_eq!(browser.reading, None);
        assert_eq!(browser.readings.len(), 1);
        browser.queue_read(pid);
        browser.select(0xcc);
        assert_eq!(browser.queued, None);
    }
    #[test]
    fn inventory_cannot_clear_a_receiver_restoration_warning() {
        let mut browser = Browser::default();
        let pid = 0x53a;
        let scan = |power: Option<crate::catalog::Battery>| crate::worker::Inventory {
            usb: vec![pid],
            battery: power.map(|v| (pid, v)).into_iter().collect(),
            ..Default::default()
        };
        browser.refresh(Ok(scan(None)), true);
        browser.select(pid);
        let control = Control::Battery(0);
        let error = format!(
            "{}: Invalid headset report",
            crate::catalog::sound::RESTORE_FAILED
        );
        browser.received(pid, Ok(vec![(control, Err(error.clone()))]));
        for power in [None, Some((61, crate::catalog::Charge::Known(false)))] {
            browser.refresh(Ok(scan(power)), false);
            assert_eq!(browser.readings[0].1, Err(error.clone()));
        }
        browser.received(
            pid,
            Ok(vec![(
                control,
                Ok(Value::Battery(61, crate::catalog::Charge::Known(false))),
            )]),
        );
        browser.refresh(
            Ok(scan(Some((62, crate::catalog::Charge::Known(true))))),
            false,
        );
        assert_eq!(
            browser.readings[0].1,
            Ok(Value::Battery(62, crate::catalog::Charge::Known(true)))
        );
    }

    #[test]
    fn hotplug_preserves_only_the_continuously_connected_editor() {
        let mut browser = Browser::default();
        let inventory = |usb| crate::worker::Inventory {
            usb,
            ..Default::default()
        };
        let mouse = 0xa7;
        let keyboard = 0x237;
        let read = || Ok(vec![(Control::Sleep(31), Ok(Value::Sleep(300)))]);
        browser.refresh(Ok(inventory(vec![mouse])), true);
        browser.received(mouse, read());
        browser.readings[0].2 = Some(Value::Sleep(600));
        for ids in [vec![mouse, keyboard], vec![mouse]] {
            browser.refresh(Ok(inventory(ids.clone())), false);
            assert_eq!(browser.connected, ids);
            assert_eq!(browser.readings[0].1, Ok(Value::Sleep(300)));
            assert_eq!(browser.readings[0].2, Some(Value::Sleep(600)));
        }
        browser.refresh(Ok(inventory(vec![keyboard])), false);
        assert!(browser.readings.is_empty());
        browser.refresh(Ok(inventory(vec![mouse])), false);
        assert!(browser.readings.is_empty());
        browser.received(mouse, read());
        assert_eq!(browser.readings[0].2, Some(Value::Sleep(300)));
        browser.refresh(Ok(inventory(vec![mouse])), true);
        assert!(browser.readings.is_empty());
        browser.received(mouse, read());
        browser.refresh(Err("Scan failed".into()), false);
        assert!(browser.readings.is_empty());
    }

    #[test]
    fn a_dongle_is_not_the_default_while_the_cable_is_connected() {
        const MODEL: u16 = 0x298;
        for receiver in PRODUCTS.values().filter(|p| {
            p.variant == "Receiver"
                && !p.dedicated()
                && matches!(p.family, "Keyboard" | "Mouse")
                && PRODUCTS[&p.model].has_hardware()
        }) {
            let (radio, cable) = (receiver.pid, receiver.model);
            for connected in [vec![radio, cable], vec![cable, radio]] {
                let mut browser = Browser::default();
                browser.discovered(Ok(connected));
                assert!(browser.receiver_beside_cable(radio), "{radio:04X}");
                assert_eq!(browser.selected, Some(cable));
                assert_eq!(browser.profile_connection(cable), Some(cable));
                browser.select(radio);
                assert_eq!(browser.profile_connection(cable), Some(radio));
            }
        }
        let mut browser = Browser::default();
        browser.discovered(Ok(vec![0x46, 0x296, 0x297, 0x298]));
        assert_eq!(browser.selected, Some(0x46));
        assert_eq!(browser.profile_connection(MODEL), Some(0x298));
        // Choosing the dongle by hand still works.
        browser.select(0x296);
        assert_eq!(browser.profile_connection(MODEL), Some(0x296));
        // Without the cable, the dongle is the connection.
        let mut wireless = Browser::default();
        wireless.discovered(Ok(vec![0x296]));
        assert_eq!(wireless.selected, Some(0x296));
        assert_eq!(wireless.profile_connection(MODEL), Some(0x296));
    }

    #[test]
    fn a_later_cable_only_replaces_an_automatic_selection() {
        let mut browser = Browser::default();
        let scan = |usb| {
            Ok(crate::worker::Inventory {
                usb,
                ..Default::default()
            })
        };
        browser.refresh(scan(vec![0x296]), true);
        browser.refresh(scan(vec![0x296, 0x297, 0x298]), false);
        assert_eq!(browser.selected, Some(0x298));
        browser.refresh(scan(vec![0x296]), false);
        assert_eq!(browser.selected, Some(0x296));
        // Re-selecting the same endpoint is an explicit choice too.
        browser.select(0x296);
        browser.refresh(scan(vec![0x296, 0x298]), false);
        assert_eq!(browser.selected, Some(0x296));
        assert_eq!(browser.profile_connection(0x298), Some(0x296));
        browser.refresh(scan(vec![0x298]), false);
        assert_eq!(browser.profile_connection(0x298), Some(0x298));

        let mut editing = Browser::default();
        editing.refresh(scan(vec![0x296]), true);
        editing.received(
            0x296,
            Ok(vec![(Control::Sleep(0x9f), Ok(Value::Sleep(300)))]),
        );
        editing.readings[0].2 = Some(Value::Sleep(600));
        editing.refresh(scan(vec![0x296, 0x298]), false);
        assert_eq!(editing.selected, Some(0x296));
        assert_eq!(editing.readings[0].2, Some(Value::Sleep(600)));
    }

    #[test]
    fn receiver_signal_refresh_expires_without_clobbering_an_indicator_edit() {
        let mut browser = Browser::default();
        let scan = |signal: Option<u8>| {
            Ok(crate::worker::Inventory {
                usb: vec![0xe6],
                receiver_quality: signal.into_iter().map(|q| (0xe6, q)).collect(),
                ..Default::default()
            })
        };
        browser.refresh(scan(None), true);
        browser.received(
            0xe6,
            Ok(vec![
                (Control::ReceiverLeds, Ok(Value::ReceiverLeds([2, 1, 3]))),
                (Control::ReceiverQuality, Ok(Value::ReceiverQuality(1))),
            ]),
        );
        let edit = Some(Value::ReceiverLeds([2, 1, 4]));
        browser.readings[0].2 = edit;
        for q in [Some(3), None, Some(4)] {
            browser.refresh(scan(q), false);
            assert_eq!(browser.readings[0].2, edit);
            assert_eq!(
                browser.readings[1].1.as_ref().ok().copied(),
                q.map(Value::ReceiverQuality)
            );
            assert_eq!(browser.readings[1].2, q.map(Value::ReceiverQuality));
        }
    }

    #[test]
    fn unrelated_receivers_and_paired_children_remain_available() {
        for (radio, other) in [
            (0x0568, 0x0567),
            (0x0a59, 0x0a57),
            (DONGLE, WIRED),
            (0x0296, 0x0292),
            (0x0061, 0x0062),
            (0x0248, 0x0249),
        ] {
            let mut browser = Browser::default();
            browser.discovered(Ok(vec![radio, other]));
            assert_eq!(browser.selected, Some(radio));
            assert!(!browser.receiver_beside_cable(radio));
        }
        let mut browser = Browser::default();
        browser.refresh(
            Ok(crate::worker::Inventory {
                usb: vec![DOCK],
                radios: [(0x0296, DOCK)].into(),
                ..Default::default()
            }),
            true,
        );
        assert_eq!(browser.profile_connection(0x0298), Some(0x0296));
        assert!(!browser.receiver_beside_cable(0x0296));
    }

    #[test]
    fn v2_navigation_uses_the_selected_connection_and_its_own_battery() {
        let mut catalog = Browser::default();
        assert_eq!(catalog.profile_connection(NAGA_V2), Some(0xa7));
        catalog.discovered(Ok(vec![0x46, 0xa9, 0xa8, 0xa7]));
        assert_eq!(catalog.profile_connection(NAGA_V2), Some(0xa7));
        catalog.select(0xa8);
        assert_eq!(catalog.profile_connection(NAGA_V2), Some(0xa8));
        catalog.received(
            0xa8,
            Ok(vec![(
                Control::Battery(31),
                Ok(Value::Battery(71, crate::catalog::Charge::Known(true))),
            )]),
        );
        assert_eq!(
            profile_charge(&catalog, NAGA_V2),
            Some((71, crate::catalog::Charge::Known(true)))
        );
        catalog.discovered(Ok(vec![0xa7]));
        assert_eq!(catalog.profile_connection(NAGA_V2), Some(0xa7));
        assert_eq!(profile_charge(&catalog, NAGA_V2), None);
        catalog.select(0x46);
        catalog.received(
            0x46,
            Ok(vec![(
                Control::Battery(31),
                Ok(Value::Battery(30, crate::catalog::Charge::Known(false))),
            )]),
        );
        assert_eq!(profile_charge(&catalog, NAGA_V2), None);
    }
    #[test]
    fn system_logo_prefers_the_explicit_effect_to_the_old_switch() {
        use crate::catalog::system::Logo;
        let mut fields =
            std::collections::BTreeMap::from([("Lid logo".to_owned(), Value::Toggle(true))]);
        migrate_editor_values(0x2b6, &mut fields);
        assert_eq!(fields["Logo Effect"], Value::Logo(Logo::Static));
        fields.insert("Lid logo".into(), Value::Toggle(false));
        fields.insert("Logo Effect".into(), Value::Logo(Logo::Breathing));
        migrate_editor_values(0x2b6, &mut fields);
        assert_eq!(fields["Logo Effect"], Value::Logo(Logo::Breathing));
        let mut fields =
            std::collections::BTreeMap::from([("Lid logo".to_owned(), Value::Toggle(true))]);
        migrate_editor_values(0x20f, &mut fields);
        assert_eq!(fields["Lid logo"], Value::Toggle(true));
    }
    #[test]
    fn opening_old_settings_only_migrates_the_editor_copy() {
        let legacy = "Saved polling (profile 1)";
        let raw = "Low battery threshold";
        let values = std::collections::BTreeMap::from([
            (legacy.into(), Value::Polling(500)),
            (raw.into(), Value::Threshold(63)),
        ]);
        let mut draft = values.clone();
        migrate_editor_values(0xb00a, &mut draft);
        assert_eq!(draft["Polling"], Value::Polling(500));
        assert_eq!(draft[raw], Value::Threshold(64));
        assert_eq!(values[legacy], Value::Polling(500));
        assert_eq!(values[raw], Value::Threshold(63));
        draft.insert(legacy.into(), Value::Polling(125));
        migrate_editor_values(0xb00a, &mut draft);
        assert_eq!(draft["Polling"], Value::Polling(500));
    }
    #[test]
    fn offline_examples_stay_out_of_the_pending_profile_summary() {
        let mut browser = Browser::default();
        let pid = 0xa7;
        browser.display_profile(pid, "A", false, &Default::default());
        let initial = Value::Dpi(800, 800);
        browser.draft_seeds.insert("DPI".into(), initial);
        browser.drafts.insert("DPI".into(), initial);
        assert!(browser.profile_draft(pid, "A", "DPI").is_none());
        let changed = Value::Dpi(1200, 1200);
        browser.drafts.insert("DPI".into(), changed);
        assert_eq!(browser.profile_draft(pid, "A", "DPI"), Some(changed));
        assert!(browser.profile_draft(pid, "B", "DPI").is_none());
        assert!(browser.profile_draft(0xa8, "A", "DPI").is_none());
        browser.display_profile(pid, "B", false, &Default::default());
        assert!(browser.draft_seeds.is_empty() && browser.drafts.is_empty());
    }

    #[test]
    fn drafts_stay_scoped_to_their_connection_and_profile() {
        let mut library = Library::default();
        let p = library.products.entry(167).or_default();
        let c = Control::Dpi { tx: 31, max: 30000 };
        let key = setting_key(c);
        p.settings
            .entry("Default".into())
            .or_default()
            .entry(167)
            .or_default()
            .insert(key.clone(), Value::Dpi(900, 1100));
        let library: Library =
            serde_json::from_slice(&serde_json::to_vec(&library).unwrap()).unwrap();
        let saved = &library.products[&167].settings["Default"];
        assert_eq!(saved[&167][&key], Value::Dpi(900, 1100));
        assert!(!saved.contains_key(&168));
        assert_ne!(
            setting_key(Control::Zone { tx: 31, zone: 4 }),
            setting_key(Control::Brightness {
                tx: 31,
                zone: 4,
                extended: true
            })
        );
        assert!(!compatible(
            167,
            Value::Polling(8000),
            Value::Polling(1000),
            Control::Polling(31)
        ));
        assert!(!compatible(
            167,
            Value::Toggle(true),
            Value::Dpi(100, 100),
            c
        ));
    }
}

#[cfg(test)]
mod calibration_tests {
    use super::*;
    #[test]
    fn v2_active_distance_edits_do_not_discard_inactive_mode() {
        let mut prefs = Preferences::new();
        let a = Distances::Asymmetric { lift: 26, land: 19 };
        let b = Distances::Standard(3);
        save_tracking(&mut prefs, a);
        save_tracking(&mut prefs, b);
        assert_eq!(saved_tracking(&prefs, true), Some(a));
        assert_eq!(saved_tracking(&prefs, false), Some(b));
        prefs.insert(tracking_key("Landing Distance"), Preference::Number(26));
        assert_eq!(saved_tracking(&prefs, true), None);
    }
}
