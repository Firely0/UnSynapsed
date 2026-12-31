//! Read-only comparison for the open editor. Opening this view never
//! commits a draft, requests a device read, touches a queue or arms replay.
use super::*;
use crate::catalog::Readings;
use crate::ui::control_target;
mod catalog;
mod dedicated;
#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq)]
pub(super) struct Observation {
    source: Source,
    target: control_target::Target,
    plate: Option<u8>,
}

impl Observation {
    fn current(app: &App, pid: u16) -> Option<Self> {
        let mut target = app.control_target(pid);
        // Previewing a different local copy does not change what we read
        // from this slot. The menu owner separately pins the local name.
        target.profile.clear();
        let source = Source::capture(app, PRODUCTS[&pid].model, pid);
        (source.confirmed() && target.verified_slot()).then(|| Self {
            source,
            target,
            plate: app.hardware.plates.get(&pid).copied(),
        })
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct MouseRead {
    source: Source,
    slot: Option<Slot>,
    id: u8,
    plate: Option<u8>,
}

impl MouseRead {
    fn current(app: &App) -> Self {
        Self {
            source: Source::capture(app, WIRED, app.pid),
            slot: app.current_mouse_slot(),
            id: app.snap.slot,
            plate: app.hardware.plates.get(&app.pid).copied(),
        }
    }
}

pub(super) struct Panel {
    owner: Owner,
    plate: Option<u8>,
    filter: Filter,
}

impl Panel {
    fn plate(app: &App, owner: &Owner) -> Option<u8> {
        // A dedicated selector uses the cable model ID on every route.
        let pid = match owner.group {
            Group::Dedicated(_) => app.pid,
            Group::Catalog(_) => owner.pid,
        };
        app.hardware.plates.get(&pid).copied()
    }

    pub(super) fn new(app: &App, owner: Owner) -> Self {
        Self {
            plate: Self::plate(app, &owner),
            owner,
            filter: Filter::All,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Filter {
    All,
    Changed,
    Saved,
    Device,
    Onboard,
    Firmware,
    Pending,
    Reconnect,
}

impl Filter {
    const ALL: [Self; 8] = [
        Self::All,
        Self::Changed,
        Self::Saved,
        Self::Device,
        Self::Onboard,
        Self::Firmware,
        Self::Pending,
        Self::Reconnect,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::All => tr("All"),
            Self::Changed => tr("Changed"),
            Self::Saved => tr("Saved"),
            Self::Device => tr("On device"),
            Self::Onboard => tr("Onboard"),
            Self::Firmware => tr("Firmware"),
            Self::Pending => tr("Pending"),
            Self::Reconnect => tr("On reconnect"),
        }
    }
}

#[derive(Default)]
struct Row {
    title: String,
    draft: Option<String>,
    saved: Option<String>,
    device: Option<String>,
    onboard: Option<String>,
    app: Option<String>,
    reconnect: Option<String>,
    firmware: bool,
    pending: bool,
    different: bool,
}

impl Row {
    fn named(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }

    fn matches(&self, filter: Filter) -> bool {
        match filter {
            Filter::All => self.app.is_some() || Filter::ALL[1..].iter().any(|&f| self.matches(f)),
            Filter::Changed => self.draft.is_some() || self.different,
            Filter::Saved => self.saved.is_some(),
            Filter::Device => self.device.is_some(),
            Filter::Onboard => self.onboard.is_some(),
            Filter::Firmware => self.firmware,
            Filter::Pending => self.draft.is_some() || self.pending,
            Filter::Reconnect => self.reconnect.is_some(),
        }
    }

    fn show(&self, ui: &mut Ui) {
        ui.strong(&self.title);
        let mut info = Vec::new();
        if let Some(draft) = &self.draft {
            info.push(trf!("Draft · {0}", draft));
        } else if self.different {
            info.push(Filter::Changed.title().into());
        }
        for (label, value) in [
            (Filter::Saved.title(), &self.saved),
            (Filter::Device.title(), &self.device),
            (Filter::Onboard.title(), &self.onboard),
            (tr("App"), &self.app),
            (Filter::Reconnect.title(), &self.reconnect),
        ] {
            if let Some(value) = value {
                info.push(if value.is_empty() {
                    label.to_owned()
                } else {
                    format!("{label} · {value}")
                });
            }
        }
        if self.firmware {
            info.push(Filter::Firmware.title().into());
        }
        if self.pending {
            info.push(Filter::Pending.title().into());
        }
        caption(ui, info.join("   •   "));
    }
}

#[derive(Default)]
struct Report {
    rows: Vec<Row>,
    current: bool,
    readable: bool,
    capacity: Option<String>,
    receipt: Option<String>,
}

impl Report {
    fn push(&mut self, row: Row) {
        if row.matches(Filter::All) {
            self.rows.push(row);
        }
    }

    fn new(app: &App, owner: &Owner) -> Self {
        let mut report = Self::default();
        let attached = owner.source.confirmed()
            && !app.stopped
            && app.hardware.inventory_current
            && !app.hardware.inventory_failed();
        let (pid, target) = match owner.group {
            Group::Catalog(_) => {
                report.readable = PRODUCTS[&owner.pid].controls.iter().any(|c| !c.read_only());
                report.current = attached
                    && app.hardware.selected == Some(owner.pid)
                    && app.hardware.connected.contains(&owner.pid)
                    && !app.hardware.readings.is_empty()
                    && !app.hardware.pending_read(owner.pid)
                    && app.profile_menu.controls.is_some()
                    && app.profile_menu.controls == Observation::current(app, owner.pid);
                report.catalog(app, owner, attached);
                (owner.pid, None)
            }
            Group::Dedicated(target) => {
                report.readable = true;
                let read = MouseRead::current(app);
                report.current = attached
                    && app.online
                    && read.source.confirmed_usb()
                    && app.profile_menu.dedicated.as_ref() == Some(&read)
                    && (target == Target::Dock || owner.slot.is_some());
                report.dedicated(app, target);
                (
                    if target == Target::Mouse {
                        app.pid
                    } else {
                        owner.pid
                    },
                    Some(target),
                )
            }
        };
        report.receipt = app.last_save_summary(pid, target);
        let pending = app
            .library
            .pending_switches
            .iter()
            .filter(|h| {
                owner.group.link_id() == Some(h.source.model)
                    && h.source.name == owner.name
                    && h.vacant(&app.library)
            })
            .count();
        if pending > 0 {
            let mut row = Row::named(format!("{} ({pending})", tr("Pending profile switches")));
            row.pending = true;
            report.push(row);
        }
        if app.assignment_pending() {
            let mut row = Row::named(tr("Current Customize draft"));
            row.pending = true;
            report.push(row);
        }
        report
            .rows
            .sort_by_key(|r| (!r.matches(Filter::Pending), !r.matches(Filter::Changed)));
        report
    }

    fn show(&self, ui: &mut Ui, filter: &mut Filter) {
        if let Some(message) = &self.receipt {
            caption(ui, message);
        }
        if let Some(capacity) = &self.capacity {
            caption(ui, capacity);
        }
        if self.readable && !self.current {
            caption(ui, tr("Read the device again to compare values."));
        }
        caption(
            ui,
            tr(
                "Saved values belong to this computer. Reconnect checks approved settings again before applying them.",
            ),
        );
        ui.horizontal_wrapped(|ui| {
            for f in Filter::ALL {
                let count = self.rows.iter().filter(|r| r.matches(f)).count();
                if count == 0 && *filter == f {
                    *filter = Filter::All;
                }
                let text = format!("{} ({count})", f.title());
                if ui
                    .add_enabled(count > 0, Button::selectable(*filter == f, text))
                    .clicked()
                {
                    *filter = f;
                }
            }
        });
        for row in self.rows.iter().filter(|r| r.matches(*filter)) {
            ui.separator();
            row.show(ui);
        }
    }
}

impl App {
    pub(in crate::ui) fn profile_controls_received(
        &mut self,
        pid: u16,
        result: Result<Readings, String>,
        verified: bool,
    ) {
        if self.hardware.selected == Some(pid) {
            self.profile_menu.controls = if verified && result.is_ok() {
                Observation::current(self, pid)
            } else {
                None
            };
        }
        self.hardware.received(pid, result);
    }

    pub(in crate::ui) fn remember_mouse_read(&mut self) {
        self.desk.mouse_unavailable = false;
        self.profile_menu.dedicated = Some(MouseRead::current(self));
    }

    // Returning to a previous slot or plate cannot make an old read current.
    // A partial settings update would otherwise copy those assignments into
    // the next snapshot and associate them with the new source.
    pub(in crate::ui) fn recheck_profile_readings(&mut self) {
        if self
            .profile_menu
            .controls
            .as_ref()
            .is_some_and(|read| Observation::current(self, read.target.pid).as_ref() != Some(read))
        {
            self.profile_menu.controls = None;
        }
        if self
            .profile_menu
            .dedicated
            .as_ref()
            .is_some_and(|read| *read != MouseRead::current(self))
        {
            self.profile_menu.dedicated = None;
            self.snap.bindings.clear();
            self.verified_keys = Default::default();
            self.desk.scanned = false;
        }
    }

    pub(in crate::ui) fn profile_status(&mut self, ctx: &Context) {
        let Some(mut panel) = self.profile_menu.status.take() else {
            return;
        };
        let owner = &panel.owner;
        if !owner.current(self) || panel.plate != Panel::plate(self, owner) {
            self.info("The device or profile changed. Open the menu again.");
            return;
        }
        let report = Report::new(self, owner);
        let region = ctx.content_rect();
        let modal = Modal::new(Id::new("profile-status")).show(ctx, |ui| {
            ui.set_width((region.width() - 42.).clamp(220., 506.));
            ui.style_mut().wrap_mode = Some(TextWrapMode::Wrap);
            heading(ui, tr("Profile status"));
            ScrollArea::vertical()
                .max_height((region.height() - 132.).clamp(104., 486.))
                .show(ui, |ui| {
                    let (device, name) = match owner.group {
                        Group::Dedicated(t) => {
                            (self.profile_device_name(t), self.profile_caption(t))
                        }
                        Group::Catalog(_) => (PRODUCTS[&owner.pid].name, owner.name.as_str()),
                    };
                    let name = format!("{device} · {name}");
                    ui.label(if let Some(slot) = owner.slot_id {
                        trf!("{0} · Slot {1}", name, slot)
                    } else {
                        name
                    });
                    report.show(ui, &mut panel.filter);
                });
            command(ui, tr("Close")).clicked()
        });
        if !modal.should_close() && !modal.inner {
            self.profile_menu.status = Some(panel);
        }
    }
}
