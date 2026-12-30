//! One desktop sink for all editors, including those running in the tray.
//! Rebuild the ordered queue from editor-owned events after each worker
//! pass. This preserves local coalescing and never retains a detached editor.
use super::*;
use crate::catalog::units::Unit;

const INTERVAL: Duration = Duration::from_millis(700);
const DISPLAY: Duration = Duration::from_millis(2600);

#[derive(Default)]
pub(in crate::ui) struct Queue {
    shown: Option<Instant>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Event {
    since: Instant,
    workspace: Option<(Unit, usize)>,
    source: Option<games::Source>,
    kind: Kind,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::ui) enum Delivery {
    Notice(String, String),
    Clear,
}

impl Delivery {
    pub(in crate::ui) fn send(self, tray: &crate::tray::Tray) {
        match self {
            Self::Notice(title, text) => tray.notify(&title, &text),
            Self::Clear => {
                #[cfg(target_os = "macos")]
                tray.clear_notice();
            }
        }
    }
}

impl App {
    // The same receiver can quietly change its child or slot. Never compare
    // its new battery with a previous device, even if the PID is the same.
    pub(super) fn update_notice_sources(&mut self) {
        let mut sources = BTreeMap::new();
        for &pid in &self.hardware.connected {
            let Some(p) = PRODUCTS.get(&pid) else {
                continue;
            };
            let model = if p.dedicated() {
                if !self.online || self.pid != pid {
                    continue;
                }
                WIRED
            } else {
                p.model
            };
            let source = games::Source::capture(self, model, pid);
            if source.confirmed()
                && self
                    .hardware
                    .connected
                    .iter()
                    .filter(|&&id| id == pid)
                    .count()
                    == 1
            {
                sources.insert(pid, source);
            }
        }
        for (pid, old) in std::mem::take(&mut self.notices.sources) {
            if sources.get(&pid) != Some(&old) {
                self.notices.disconnected(pid);
            }
        }
        self.notices
            .pending
            .retain(|(pid, _), _| pid.is_none_or(|p| sources.contains_key(&p)));
        self.notices
            .sensitivity
            .retain(|pid, _| sources.contains_key(pid));
        self.notices.sources = sources;
    }

    fn notice_title(&self, pid: Option<u16>) -> String {
        let name = match pid {
            Some(id) if id == self.pid && self.online => route(id).model.name,
            Some(id) => PRODUCTS.get(&id).map_or("UnSynapsed", |p| p.name),
            None => "UnSynapsed",
        };
        match self.devices.current {
            Some((_, number)) => format!("{name} ({number})"),
            None => name.to_owned(),
        }
    }
}

impl Queue {
    pub(in crate::ui) fn poll<'a>(
        &mut self,
        ctx: &Context,
        tray: bool,
        editors: impl Iterator<Item = &'a mut App>,
        now: Instant,
    ) -> Option<Delivery> {
        let editors = editors.collect::<Vec<_>>();
        // A logic-only tick may already have the updated viewport metadata
        // while the painted frame's focus bit still describes the last frame.
        let background =
            tray && ctx.input(|i| {
                i.viewport().visible() == Some(false)
                    || (!i.focused && i.viewport().focused != Some(true))
            }) && !editors
                .iter()
                .any(|app| app.recorder.is_some() || app.editor.game_take.is_some());
        let mut queue = BTreeMap::new();
        let mut audio = None;
        let mut waiting = false;
        let mut enabled = false;
        for app in editors {
            enabled |= app.notice_preferences().enabled;
            audio = app.collect_notices(tray, background).or(audio);
            // Only the oldest eligible event in each workspace can win
            // this pass. Pending edits and cancellations stay local.
            if let Some((since, pid, kind)) = app.notices.next(now) {
                let event = Event {
                    since,
                    workspace: app.devices.current,
                    source: pid.and_then(|pid| app.notices.sources.get(&pid).copied()),
                    kind,
                };
                queue.insert(event, app);
            } else {
                waiting |= !app.notices.pending.is_empty();
            }
        }
        if !background || !enabled {
            return self.shown.take().map(|_| Delivery::Clear);
        }
        let mut delivery = None;
        if let Some(message) = audio {
            // Recovery is immediate. Only the fixed localized message may
            // reach the OS, never endpoint names or worker diagnostics.
            delivery = Some(Delivery::Notice(
                tr("System audio").into(),
                tr(message).into(),
            ));
        } else if self
            .shown
            .is_none_or(|t| now.saturating_duration_since(t) >= INTERVAL)
            && let Some((_, app)) = queue.pop_first()
            && let Some((pid, text)) = app.notices.ready(now)
        {
            delivery = Some(Delivery::Notice(app.notice_title(pid), text));
            waiting |= !app.notices.pending.is_empty();
        }
        if waiting || !queue.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if delivery.is_some() {
            self.shown = Some(now);
        }
        if let Some(t) = self.shown {
            let left = DISPLAY.saturating_sub(now.saturating_duration_since(t));
            if left.is_zero() {
                self.shown = None;
                return Some(Delivery::Clear);
            }
            ctx.request_repaint_after(left);
        }
        delivery
    }
}

#[cfg(test)]
mod tests;
