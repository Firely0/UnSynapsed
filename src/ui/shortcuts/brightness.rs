//! The Control Pod sends one event per notch. Bound the backlog and tie it
//! to the original shortcut, profile and set of connected outputs.
use super::*;
use crate::brightness::{Request, Targets, Turns};
use crate::catalog::scenes;
use std::time::Instant;

pub(super) fn label(action: backlight::Action) -> &'static str {
    match action {
        backlight::Action::Up => tr("Global brightness up"),
        backlight::Action::Down => tr("Global brightness down"),
        backlight::Action::Toggle => tr("Toggle global brightness"),
    }
}

struct Burst {
    start: Instant,
    keys: BTreeMap<Chord, backlight::Action>,
    request: Request,
}
#[derive(Default)]
pub(super) struct Pending {
    pub(super) running: bool,
    waiting: Option<Burst>,
}
impl Pending {
    pub(super) fn clear(&mut self) {
        self.waiting = None;
    }
}

impl App {
    pub(super) fn brightness_targets(&self) -> Targets {
        if self.hardware.lighting_disabled {
            return Targets::default();
        }
        let mut products = BTreeMap::new();
        let mut seen = BTreeMap::new();
        for &pid in &self.hardware.connected {
            if self.hardware.allows_lighting(pid) && scenes::adaptive::candidate(pid) {
                let model = PRODUCTS[&pid].model;
                if let Some(&old) = seen.get(&model) {
                    products.remove(&old);
                    continue;
                }
                seen.insert(model, pid);
                products.insert(pid, self.active_catalog_slot(pid));
            }
        }
        Targets {
            dedicated: (self.online && self.snap.slot > 0).then_some((self.pid, self.snap.slot)),
            products,
        }
    }

    pub(super) fn queue_brightness(&mut self, key: Chord, action: backlight::Action) {
        let targets = self.brightness_targets();
        if targets.is_empty() {
            self.msg = "No available Chroma lighting outputs.".into();
            return;
        }
        let pending = &mut self.shortcuts.levels;
        if pending.waiting.as_ref().is_some_and(|b| {
            b.request.targets != targets || b.start.elapsed() > Duration::from_millis(300)
        }) {
            pending.clear();
        }
        let b = pending.waiting.get_or_insert_with(|| Burst {
            start: Instant::now(),
            keys: BTreeMap::new(),
            request: Request {
                targets,
                turns: Turns::default(),
            },
        });
        if b.request.turns.push(action) {
            b.keys.insert(key, action);
        }
    }
    pub(super) fn flush_brightness(&mut self) {
        if self.pending.is_some() {
            return;
        }
        let Some(b) = self.shortcuts.levels.waiting.take() else {
            return;
        };
        if b.start.elapsed() > Duration::from_millis(300)
            || b.request.targets != self.brightness_targets()
            || !b.keys.iter().all(|(key, action)| {
                self.global_links().iter().any(|l| {
                    l.enabled
                        && l.chord == *key
                        && l.action == Destination::GlobalBrightness(*action)
                })
            })
        {
            return;
        }
        self.send(Job::GlobalBrightness(b.request));
        self.shortcuts.levels.running = self.pending.is_some();
    }
    pub(in crate::ui) fn brightness_received(&mut self) {
        self.shortcuts.levels.running = false;
    }
}
