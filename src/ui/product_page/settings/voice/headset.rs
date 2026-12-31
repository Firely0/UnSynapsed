//! Explicit controls for a verified Windows adapter monitor. The OS input
//! mute and the saved local sidetone percentage are independent.
use super::*;
use crate::catalog::levels::{
    Change, Channel, Edit, Flow, Request,
    monitor::{Action, Reading, Status, Target},
};
use std::time::{Duration, Instant};

const AMBIGUOUS: &str = "Windows could not isolate headset monitoring from other controls. Check the connection and refresh the headset.";
const ACTIVE: &str = "Turn off headset sidetone before using local monitoring or Mic Preview.";

pub(super) fn blocked(input: &Channel) -> Option<&'static str> {
    match input.usb.sidetone? {
        Status::Ambiguous => Some(AMBIGUOUS),
        Status::Verified(r) if !r.muted() => Some(ACTIVE),
        _ => None,
    }
}

// Keep only numeric readings for the brief review. Device names and
// instance paths do not enter UI memory or a reconnect profile.
#[derive(Clone)]
struct Review {
    reading: Reading,
    levels: Vec<f32>,
    mic_muted: Option<bool>,
    action: Action,
    target: Target,
    frame: u64,
    started: Instant,
}

fn state(muted: bool, db: f32) -> String {
    format!("{} · {db} dB", if muted { tr("Off") } else { tr("On") })
}

fn editor(
    ui: &mut Ui,
    pid: u16,
    input: &Channel,
    output: &str,
    r: Reading,
    ready: bool,
) -> Option<Request> {
    caption(ui, format!("{} → {output}", input.label));
    caption(ui, state(r.muted(), r.db()));
    caption(
        ui,
        tr(
            "Only the headset monitor changes. Unmute the mic separately to enable it. UnSynapsed limits new activations and increases to −18 dB.",
        ),
    );
    let id = ui.make_persistent_id(("native-monitor", pid));
    let frame = ui.ctx().cumulative_frame_nr();
    let focused = ui.is_enabled() && ui.input(|i| i.focused);
    let mut pending = ui.data(|d| d.get_temp::<Review>(id)).filter(|review| {
        focused
            && frame <= review.frame.saturating_add(1)
            && review.started.elapsed() < Duration::from_secs(15)
            && review.reading == r
            && input.muted == review.mic_muted
            && input.levels == review.levels
            && r.next(review.action, input.muted) == Some(review.target)
    });
    let mut request = None;
    if let Some(review) = &mut pending {
        review.frame = frame;
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let target = review.target;
        ui.label(format!(
            "{} → {}",
            state(r.muted(), r.db()),
            state(target.muted(), target.db())
        ));
        ui.horizontal_wrapped(|ui| {
            if primary(ui, tr("Confirm"), ready && focused) {
                request = Some(Request {
                    pid,
                    flow: Flow::Capture,
                    edit: Some(Edit {
                        before: input.clone(),
                        change: Change::Sidetone(target),
                    }),
                });
                pending = None;
            }
            if command(ui, tr("Cancel")).clicked() {
                pending = None;
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            for (label, action) in [
                if r.muted() {
                    ("Enable", Action::Enable)
                } else {
                    ("Disable", Action::Disable)
                },
                ("Volume down", Action::Quieter),
                ("Volume up", Action::Louder),
            ] {
                let target = r.next(action, input.muted);
                if ui
                    .add_enabled_ui(focused && ready && target.is_some(), |ui| {
                        command(ui, tr(label))
                    })
                    .inner
                    .clicked()
                    && let Some(target) = target
                {
                    pending = Some(Review {
                        reading: r,
                        levels: input.levels.clone(),
                        mic_muted: input.muted,
                        action,
                        target,
                        frame,
                        started: Instant::now(),
                    });
                }
            }
        });
    }
    ui.data_mut(|d| {
        if let Some(review) = pending {
            d.insert_temp(id, review);
        } else {
            d.remove::<Review>(id);
        }
    });
    request
}

pub(super) fn show(ui: &mut Ui, app: &mut App, p: &Product) -> bool {
    if !app.hardware.connected.contains(&p.pid)
        || app.hardware.selected != Some(p.pid)
        || app.catalog_preview(p.pid)
    {
        return false;
    }
    let Some(input) = app.hardware.mixer.preview_channel(p.pid).cloned() else {
        return false;
    };
    let Some(status) = input.usb.sidetone else {
        return false;
    };
    ui.label(tr("Headset sidetone"));
    let r = match status {
        Status::Unavailable => {
            caption(
                ui,
                tr(
                    "Windows did not report a separate headset monitor. Turn off any other monitoring before listening.",
                ),
            );
            return false;
        }
        Status::Ambiguous => {
            caption(ui, tr(AMBIGUOUS));
            return true;
        }
        Status::Verified(r) => r,
    };
    if app.output_list().is_none() {
        app.refresh_speakers();
    }
    let output = app
        .output_list()
        .and_then(|result| result.as_ref().ok())
        .and_then(|list| {
            list.available
                .iter()
                .find(|o| o.key == r.output() && o.pid == Some(p.pid))
        });
    if let Some(output) = output {
        let busy = app.surround.is_some()
            || app.processing_apps()
            || app.mixer.session.is_some()
            || app.audio_route.active();
        let profile = app
            .library
            .products
            .get(&p.model)
            .map_or("Default", |set| set.selected.as_str());
        if busy {
            caption(ui, state(r.muted(), r.db()));
            caption(ui, tr("Stop the other playback or mic preview first."));
        } else if let Some(request) = ui
            .push_id(("headset-monitor", profile), |ui| {
                editor(
                    ui,
                    p.pid,
                    &input,
                    &output.label,
                    r,
                    app.confirmation.is_none() && app.pending.is_none(),
                )
            })
            .inner
        {
            app.send(Job::SystemAudio(request));
        }
    } else {
        caption(ui, tr("Connect the headset output to listen."));
        if primary(
            ui,
            tr("Refresh channels"),
            app.pending.is_none() && app.confirmation.is_none(),
        ) {
            app.refresh_speakers();
        }
    }
    if !r.muted() {
        caption(ui, tr(ACTIVE));
    }
    !r.muted()
}

#[cfg(test)]
mod tests;
