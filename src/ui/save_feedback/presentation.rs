//! Render save feedback outside the editor layout. A discrepancy stays
//! available until the user dismisses it or starts a fresh read.
use super::*;

impl App {
    fn notice_pid(&self) -> Option<u16> {
        let pid = self.hardware.selected?;
        match self.page {
            Screen::Devices => Some(pid),
            Screen::Product if self.product.opened(pid) => Some(pid),
            _ => None,
        }
    }

    pub(in crate::ui) fn save_notice(&mut self, ctx: &Context) {
        // Dedicated editors already have the detailed worker toast. Product
        // pages keep their failure text in place and add a brief confirmation
        // without changing the layout underneath a slider.
        if self.pending.is_some()
            || self.confirmation.is_some()
            || self.desk.message.is_some()
            || self.report.showing()
        {
            return;
        }
        let (Some(pid), Some(receipt)) = (self.notice_pid(), self.saves.last.as_ref()) else {
            return;
        };
        let different = matches!(receipt.outcome, Outcome::Different { .. });
        let delay = Duration::from_millis(2800);
        if !different {
            if self.desk.hide_notices || receipt.since.elapsed() >= delay {
                return;
            }
            ctx.request_repaint_after(delay.saturating_sub(receipt.since.elapsed()));
        }
        let Some(summary) = self.last_save_summary(pid, None) else {
            return;
        };
        let mut read = false;
        let mut close = false;
        Area::new(Id::new("save-result"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16., -16.))
            .interactable(different)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(PANEL)
                    .stroke(Stroke::new(1., EDGE))
                    .corner_radius(4)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_max_width((ctx.content_rect().width() - 56.).clamp(120., 450.));
                        ui.label(&summary);
                        if different {
                            ui.horizontal_wrapped(|ui| {
                                let allow = self.hardware.connected.contains(&pid)
                                    && !self.hardware.pending_read(pid)
                                    && !self.stopped
                                    && !self.closing
                                    && !self.pair.busy()
                                    && !self.switching_busy()
                                    && self.recorder.is_none()
                                    && !self.product.memory_busy()
                                    && !self.edits_pending()
                                    && !self.playback.get(&pid).is_some_and(|s| s.blocks_inspect());
                                read = primary(ui, tr("Read controls"), allow);
                                self.device_report_button(ui, Some(pid));
                                close = small(ui, tr("Close")).clicked();
                            });
                        }
                    });
            });
        if close || read {
            self.saves.last = None;
        }
        if read {
            self.send(Job::Inspect(pid));
        }
    }
}

impl Receipt {
    pub(super) fn summary(&self) -> String {
        let pid = self.scope.pid();
        let reading = |c: Control, v: Value| {
            if let Value::Brightness(raw) = v {
                // Keep distinct raw values distinguishable without repeating
                // "brightness" three times in a mismatch notice.
                let tenths = (u32::from(raw) * 1000 + 127) / 255;
                if tenths.is_multiple_of(10) {
                    return format!("{}%", tenths / 10);
                }
                return format!("{}.{}%", tenths / 10, tenths % 10);
            }
            hardware::reading(pid, c, v)
        };
        let result = match self.outcome {
            Outcome::Local => return tr("Saved on this computer").into(),
            Outcome::LocalInput(panel) => {
                return trf!(
                    "Saved on this computer. Review playback under {0}.",
                    format!("{} → {}", tr("Customize"), tr(panel))
                );
            }
            Outcome::Playback => {
                return tr("Saved on this PC. Keep UnSynapsed running for playback.").into();
            }
            Outcome::AppRule => tr("Active while UnSynapsed is running.").into(),
            Outcome::ActiveSlot(slot) => trf!("Onboard slot {0} is active.", slot),
            Outcome::Stored(slot) => trf!("Verified in onboard slot {0}.", slot),
            Outcome::Live => tr("Live change verified. Onboard profiles unchanged.").into(),
            Outcome::Confirmed(Some((c, v))) => {
                let result = trf!(
                    "Device confirmed {0}",
                    format!(
                        "{} · {}",
                        tr(hardware::control_title(pid, c)),
                        reading(c, v)
                    )
                );
                if matches!(c, Control::Brightness { extended: true, .. })
                    && let Editor::Catalog(t) = &self.scope.editor
                    && t.verified_slot()
                    && let Some(slot) = t.slot
                {
                    format!("{} · {result}", trf!("Slot {0}", slot))
                } else {
                    result
                }
            }
            Outcome::Confirmed(None) => tr("Device confirmed the change.").into(),
            Outcome::Acknowledged => tr("Sent to the device. It cannot confirm this value.").into(),
            Outcome::Unavailable => tr("Sent to the device. Could not confirm the value.").into(),
            Outcome::NotSent => tr("The requested change was not sent.").into(),
            Outcome::Uncertain => {
                tr("Could not confirm the change. Check the device before trying again.").into()
            }
            Outcome::Different {
                control,
                requested,
                actual,
                saved_rate,
            } => {
                let (requested, reported) = match (requested, actual) {
                    (Value::Threshold(a), Value::Threshold(b))
                        if crate::catalog::power::threshold_percent_for(pid, a)
                            == crate::catalog::power::threshold_percent_for(pid, b) =>
                    {
                        // Distinct raw bytes can display the same percentage.
                        let exact =
                            |n| format!("{} ({n}/255)", reading(control, Value::Threshold(n)));
                        (exact(a), exact(b))
                    }
                    _ => (reading(control, requested), reading(control, actual)),
                };
                comparison(
                    hardware::control_title(pid, control),
                    requested,
                    reported,
                    saved_rate,
                )
            }
            Outcome::NoWrite => tr("No device write needed.").into(),
            Outcome::MouseDifference(diff) => {
                let dpi = |[x, y]: [u16; 2]| {
                    if x == y {
                        format!("{x} DPI")
                    } else {
                        format!("{x} × {y} DPI")
                    }
                };
                match diff {
                    Difference::Brightness(a, b) => {
                        comparison("Brightness", format!("{a}%"), format!("{b}%"), None)
                    }
                    Difference::Threshold(a, b) => comparison(
                        "Low battery threshold",
                        format!("{a}%"),
                        format!("{b}%"),
                        None,
                    ),
                    Difference::Sleep(a, b) => {
                        comparison("Sleep", format!("{a} s"), format!("{b} s"), None)
                    }
                    Difference::Dpi(a, b) => comparison("Sensitivity", dpi(a), dpi(b), None),
                    Difference::Polling {
                        requested,
                        live,
                        stored,
                    } => comparison(
                        "Polling Rate",
                        format!("{requested} Hz"),
                        format!("{live} Hz"),
                        stored,
                    ),
                    Difference::Other => tr("The device reported a different value.").into(),
                }
            }
        };
        if self.on_disk {
            format!("{}\n{result}", tr("Saved on this computer"))
        } else {
            result
        }
    }
}

fn comparison(
    title: &str,
    requested: String,
    reported: String,
    saved_rate: Option<(u8, u16)>,
) -> String {
    let detail = match saved_rate {
        Some((slot, hz)) => trf!(
            "Requested {0} · Live {1} · Slot {2} reported {3} Hz",
            requested,
            reported,
            slot,
            hz
        ),
        None if requested != reported => {
            trf!("Requested {0} · Device reported {1}", requested, reported)
        }
        None => tr("The device reported a different value.").into(),
    };
    format!("{} · {detail}", tr(title))
}
