//! A live control has a device reading, an optional compatible profile value
//! and a separate edit buffer. Loading or reverting a value is a preview.
//! Only the caller can save the profile, ask for approval or send a job.
use super::*;

// The original reading index still scopes the widget ID when another
// control replaces a brightness row on a full device card.
pub(super) struct Layout<'a> {
    pid: u16,
    card: ControlCard,
    group: Option<&'a str>,
    header: Option<Control>,
    keyboard_backlight: bool,
    hide_stored_basilisk: bool,
    hide_stored_argb: bool,
}

impl<'a> Layout<'a> {
    pub(super) fn new(
        hardware: &Browser,
        pid: u16,
        card: ControlCard,
        group: Option<&'a str>,
        header: Option<Control>,
        live_brightness: bool,
    ) -> Self {
        let keyboard_backlight = crate::catalog::quick_lighting::single_backlight(
            pid,
            hardware.display_rows().iter().map(|(c, _, _)| *c),
        )
        .is_some();
        // The 35K needs both logo and wheel levels plus the master zone.
        let hide_stored_basilisk = live_brightness
            && matches!(pid, 0x00cc | 0x00cd)
            && [1, 4, 10].into_iter().all(|zone| {
                hardware.display_rows().iter().any(|(c, result, _)| {
                    *c == (Control::Zone { tx: 0x1f, zone })
                        && matches!(result, Ok(Value::Brightness(_)))
                })
            });
        let hide_stored_argb = live_brightness
            && pid == crate::catalog::strips::USB
            && complete_argb_live_brightness(pid, hardware.display_rows());
        Self {
            pid,
            card,
            group,
            header,
            keyboard_backlight,
            hide_stored_basilisk,
            hide_stored_argb,
        }
    }

    pub(super) fn replaced(&self, c: Control) -> bool {
        match c {
            Control::Brightness {
                tx: 0x1f,
                extended: true,
                zone: 1 | 4,
            } => self.hide_stored_basilisk,
            Control::Brightness {
                tx: 0x3f,
                extended: true,
                zone: 26..=31,
            } => self.hide_stored_argb,
            Control::Zone { zone: 5, .. } => self.keyboard_backlight,
            Control::BladeBrightness => {
                self.group.is_some() && crate::catalog::system::dual_power(self.pid)
            }
            _ => false,
        }
    }

    pub(super) fn heading(
        &self,
        ui: &mut Ui,
        c: Control,
        read: bool,
        next: Option<&Value>,
    ) -> (bool, bool) {
        let pid = self.pid;
        let show_name = self.header != Some(c)
            && self.group.is_none_or(|group| {
                !(group == "Polling Rate" && c.label() == "Polling"
                    || group.eq_ignore_ascii_case(control_title(pid, c)))
            });
        let menu = self.group.is_some()
            && !c.live_only_for(pid)
            && !c.read_only()
            && !separate_equalizer(c)
            && read
            && next.is_some()
            && !matches!(next, Some(Value::StreamLevel(_)));
        let inline_power = matches!(next, Some(Value::Toggle(_)) if idle_power_toggle(pid, c))
            || self.card == ControlCard::Power
                && compact_idle_duration(pid, c)
                && read
                && next.is_some();
        if self.card == ControlCard::Wheel {
            if c == Control::SmartReel {
                ui.separator();
            }
        } else if show_name
            && !matches!(
                c,
                Control::Processor(_) | Control::GameMode { .. } | Control::BladeGame
            )
            && self.card == ControlCard::Standard
            && !c.polling_control()
        {
            ui.separator();
        }
        if self.card == ControlCard::Power
            && matches!(
                c,
                Control::Timer(
                    crate::catalog::timers::Field::DimTime(_)
                        | crate::catalog::timers::Field::SleepTime(_),
                    _
                )
            )
        {
            ui.add_space(2.);
        }
        if show_name && !menu && !inline_power {
            let title = match c {
                Control::Zone {
                    tx: 0x3f,
                    zone: zone @ 26..=31,
                } if self.hide_stored_argb => Control::Brightness {
                    tx: 0x3f,
                    extended: true,
                    zone,
                }
                .label(),
                _ => control_title(pid, c),
            };
            overline(ui, tr(title));
        }
        (show_name, menu)
    }
}

fn separate_equalizer(c: Control) -> bool {
    matches!(
        c,
        Control::MicEq | Control::PlaybackEq | Control::BluetoothEq(_)
    )
}

// Show a successful reading. Return whether it has an inline editor.
pub(super) fn show_reading(ui: &mut Ui, pid: u16, c: Control, old: Value, menu: bool) -> bool {
    if let Value::ReceiverQuality(q) = old {
        let tint = match q {
            1 => Color32::RED,
            2 => Color32::from_rgb(255, 127, 0),
            3 => Color32::YELLOW,
            _ => Color32::GREEN,
        };
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(14., 14.), Sense::hover());
            ui.painter().circle_filled(r.center(), 6., tint);
            ui.label(control_value(old));
        });
        return false;
    }
    if !menu && !matches!(c, Control::Threshold(_) | Control::BluetoothThreshold) {
        let value = match (c, old) {
            (Control::Pump, Value::Pump(temp, rpm)) => {
                let coolant = cooler::temperature(temp, cooler::fahrenheit(ui));
                format!("{rpm} RPM · {} {coolant}", tr("Coolant temperature"))
            }
            (Control::Radiator, Value::FanSpeed(rpm)) => format!("{} · {rpm} RPM", tr("Measured")),
            _ => reading(pid, c, old),
        };
        caption(ui, trf!("On device · {0}", value));
    }
    if separate_equalizer(c) {
        caption(ui, trf!("Edit the equalizer from {0}.", tr(c.tab_for(pid))));
        return false;
    }
    if c.read_only() {
        if matches!(c, Control::BluetoothStages { .. }) {
            caption(
                ui,
                tr(
                    "Read only. Editing requires profile 1 to be active and all five DPI stages to be verified.",
                ),
            );
        }
        return false;
    }
    true
}

pub(super) struct Row {
    pub pid: u16,
    pub control: Control,
    pub old: Value,
    pub stored: Option<Value>,
    pub unavailable: Option<u16>,
    pub card: ControlCard,
    pub menu: bool,
    pub show_name: bool,
}

impl Row {
    pub(super) fn enable(
        &self,
        ui: &mut Ui,
        ready: bool,
        threshold_warning: Option<&str>,
        dimming_ready: bool,
    ) -> bool {
        let ready = if matches!(
            self.control,
            Control::Threshold(_) | Control::BluetoothThreshold
        ) && let Some(warning) = threshold_warning
        {
            caption(ui, notice(warning));
            false
        } else if self.control == Control::SmartDimming && !dimming_ready {
            caption(
                ui,
                tr("Could not verify the lighting controller. Refresh the device."),
            );
            false
        } else {
            ready
        };
        if !ready {
            // The worker consumes the current reading and supplies a
            // fresh one after each write. Don't lose edits in flight.
            ui.disable();
        }
        ready
    }

    // Resolve the menu before taking the gesture snapshot, even for a
    // saved polling rate the current receiver cannot offer.
    pub(super) fn load_preview(
        &self,
        ui: &mut Ui,
        edit: &mut Value,
        independent_dpi: bool,
        rate_limit: u16,
    ) -> Choice {
        let Self {
            pid,
            control: c,
            old,
            stored,
            menu,
            show_name,
            card,
            ..
        } = *self;
        if let (Some(Value::Dynamic(saved)), Value::Dynamic(live)) = (stored, &mut *edit)
            && old == Value::Dynamic(*live)
            && live.matches(saved)
            && live.enabled
        {
            live.custom = saved.custom;
        }
        let choice = if menu {
            profile_menu(
                ui,
                pid,
                c,
                *edit,
                stored,
                Some(old),
                (
                    show_name,
                    independent_dpi && matches!(c, Control::Stages { .. }),
                ),
            )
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
            Choice::Device => *edit = old,
            _ => {}
        }
        // A valid saved rate can exceed this connection's current
        // choices. Keep the reading visible with no button selected.
        let unlisted_rate = matches!(old, Value::Polling(hz)
            if hz > rate_limit || !c.rates_for(pid).contains(&hz));
        let rate_differs = matches!(old, Value::Polling(_)) && stored.is_some_and(|v| v != old);
        if card != ControlCard::Wheel
            && menu
            && (old != *edit || unlisted_rate || rate_differs)
            && !matches!(c, Control::Threshold(_) | Control::BluetoothThreshold)
        {
            caption(ui, trf!("On device · {0}", reading(pid, c, old)));
        }
        choice
    }

    // Keep these messages below the rails. A changing caption above a
    // slider would move the target under a held pointer.
    pub(super) fn details(&self, ui: &mut Ui, edit: Value) {
        let Self {
            pid,
            control: c,
            old,
            stored,
            menu,
            card,
            unavailable,
            ..
        } = *self;
        if card == ControlCard::Wheel && menu && old != edit {
            caption(ui, trf!("On device · {0}", reading(pid, c, old)));
        }
        if let Value::Threshold(level) = old
            && (card != ControlCard::Power || !menu)
        {
            caption(ui, threshold_status(pid, Some(level), stored));
        }
        if let Some(hz) = unavailable {
            unavailable_rate_caption(ui, hz);
        } else if let Some(Value::Polling(hz)) = stored
            && Some(old) != stored
        {
            caption(ui, trf!("Saved in this profile · {0} Hz", hz));
        }
    }

    pub(super) fn differs(&self, next: Value) -> bool {
        self.old != next
            && match (self.old, next) {
                (Value::Threshold(a), Value::Threshold(b)) => {
                    power::threshold_percent_for(self.pid, a)
                        != power::threshold_percent_for(self.pid, b)
                }
                (Value::Dynamic(a), Value::Dynamic(b)) => !a.matches(b),
                (Value::Picture(a), Value::Picture(b)) => !a.same(b),
                (Value::Framing(a), Value::Framing(b)) => a.axes != b.axes,
                (Value::Optics(a), Value::Optics(b)) => !a.same(b),
                _ => true,
            }
    }

    // A completed gesture can propose a direct change. Other controls
    // require an explicit write or review action even after a local save.
    pub(super) fn device_change(
        &self,
        ui: &mut Ui,
        edit: &mut Value,
        changed: bool,
        committed: bool,
        save_requested: bool,
    ) -> Option<Change> {
        let Self {
            pid,
            control: c,
            old,
            stored,
            ..
        } = *self;
        let change = Change {
            pid,
            control: c,
            previous: old,
            next: *edit,
        };
        if changed
            && committed
            && !matches!(
                c,
                Control::Tracking | Control::SurfaceTracking | Control::Cooler(_) | Control::Ports
            )
        {
            return Some(change);
        }
        let mut write = None;
        // The regular preset can echo the exact color while the
        // keyboard stays dark. Allow an explicit retry of that color.
        if !changed
            && static_frame::keyboard_static(pid, c, *edit)
            && command(ui, tr("Send keyboard color…")).clicked()
        {
            write = Some(change);
        }
        if !save_requested
            && old == *edit
            && power_or_polling(c)
            && let Some(value) = stored.filter(|v| self.differs(*v))
            && command(ui, trf!("Apply saved {0}", reading(pid, c, value))).clicked()
        {
            write = Some(Change {
                next: value,
                ..change
            });
        }
        if changed
            && (stored == Some(*edit)
                || matches!(
                    c,
                    Control::Tracking
                        | Control::SurfaceTracking
                        | Control::PerformanceMode
                        | Control::Cooler(_)
                        | Control::Ports
                        | Control::Camera(_)
                )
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
                    *edit = old;
                }
            });
        }
        write
    }
}

pub(super) fn unavailable_rate_caption(ui: &mut Ui, hz: u16) {
    caption(
        ui,
        trf!(
            "Saved in this profile · {0} Hz. Unavailable on this connection.",
            hz
        ),
    );
}
