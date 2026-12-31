//! A global shortcut stores only its desktop action. Optional Wi-Fi choices
//! are kept in this window and tied to already-open override instances.
use super::*;
use crate::{
    brightness::Turns,
    wifi::{
        self,
        room::{Control, Instance, ShortcutPermit},
    },
};
use std::time::Instant;
mod editor;
pub(super) use editor::Edit;
#[cfg(test)]
mod tests;

const SKIP: &str = "Busy lights and streams using Ambient or Chroma Link are skipped.";
const SESSION: &str = "Select Wi-Fi lights for this shortcut until override ends. Set all active Studio layers to All devices. Brightness changes live effects only.";

struct Grant {
    link: Link,
    lights: BTreeSet<Instance>,
    permit: ShortcutPermit,
    since: Instant,
    skipped: Vec<(String, &'static str)>,
}

#[derive(Default)]
pub(super) struct Grants(BTreeMap<Chord, Grant>);

impl Grants {
    pub(super) fn retain_links(&mut self, links: &[Link]) {
        self.0.retain(|_, grant| links.contains(&grant.link));
    }
    pub(super) fn commit(&mut self, link: Link, edit: Edit) {
        let key = link.chord;
        self.0.remove(&key);
        if link.enabled && edit.binding.as_ref() == Some(&link) && !edit.lights.is_empty() {
            self.0.insert(
                key,
                Grant {
                    link,
                    lights: edit.lights,
                    permit: ShortcutPermit::default(),
                    since: Instant::now(),
                    skipped: vec![],
                },
            );
        }
    }
}

impl State {
    pub(in crate::ui) fn clear_room_shortcuts(&mut self) {
        self.room = Default::default();
        if let Some(d) = &mut self.editing {
            d.lights = Default::default();
        }
        self.levels.clear();
    }

    pub(in crate::ui) fn room_scenes_changed(
        &mut self,
        before: &BTreeMap<String, crate::studio::Timeline>,
        after: &BTreeMap<String, crate::studio::Timeline>,
    ) {
        let changed = |action: &Destination| match action {
            Destination::Room(studio::Choose::Specific(name)) => {
                before.get(name) != after.get(name)
            }
            Destination::Room(_) => true,
            _ => false,
        };
        // A changed timeline or cycle must be reviewed again. Never turn a
        // previously device-only action into a new network stream on import.
        self.room.0.retain(|_, g| !changed(&g.link.action));
        if let Some(d) = &mut self.editing
            && d.action.as_ref().is_some_and(changed)
        {
            d.lights = Default::default();
        }
    }
}

#[derive(Default)]
pub(super) struct Press {
    ready: BTreeMap<Instance, (u64, String)>,
    skipped: Vec<(String, &'static str)>,
}

impl Press {
    pub(super) fn empty(&self) -> bool {
        self.ready.is_empty() && self.skipped.is_empty()
    }
}

fn title<'a>(lights: impl Iterator<Item = &'a Control>) -> Option<&'a str> {
    lights
        .filter_map(|c| c.playing.as_ref())
        .find(|t| t.effect().is_none() && t.current())
        .map(|t| t.name())
}

impl App {
    pub(super) fn has_live_light(&self) -> bool {
        !self.hardware.lighting_disabled
            && self
                .wifi
                .controlled_lights()
                .any(|c| c.stream_ticket().is_some() && c.playing.is_some())
    }

    pub(super) fn light_press(&self, key: Chord, action: &Destination, at: Instant) -> Press {
        let mut result = Press::default();
        let Some(grant) = self.shortcuts.room.0.get(&key) else {
            return result;
        };
        if self.hardware.lighting_disabled
            || at < grant.since
            || &grant.link.action != action
            || !self.global_links().contains(&grant.link)
        {
            return result;
        }
        for c in self
            .wifi
            .controlled_lights()
            .filter(|c| grant.lights.contains(&c.instance()))
        {
            let name = self.wifi.lights.title(c.light);
            if let Some(ticket) = c.ticket_at(c.instance(), at)
                && (!matches!(action, Destination::GlobalBrightness(_)) || c.playing.is_some())
            {
                result.ready.insert(c.instance(), (ticket, name));
            } else {
                result.skipped.push((
                    name,
                    editor::unavailable(c, matches!(action, Destination::GlobalBrightness(_)))
                        .unwrap_or(SKIP),
                ));
            }
        }
        result
    }

    fn report_lights(&mut self, key: Chord, skipped: Vec<(String, &'static str)>) {
        if let Some(grant) = self.shortcuts.room.0.get_mut(&key) {
            if let Some((name, reason)) = skipped.first() {
                self.msg = trf!("Skipped    {0} · {1}", name, tr(reason));
            }
            grant.skipped = skipped;
        }
    }

    pub(super) fn choose_scene(&mut self, key: Chord, choice: studio::Choose, at: Instant) {
        if !self.scene_ready() || self.hardware.lighting_disabled {
            return;
        }
        let Press { ready, mut skipped } =
            self.light_press(key, &Destination::Room(choice.clone()), at);
        let current = title(
            self.wifi
                .controlled_lights()
                .filter(|c| ready.contains_key(&c.instance())),
        );
        let Some((name, targets)) = self.shortcut_scene(&choice, !ready.is_empty(), current) else {
            self.msg = if self.timelines().is_empty() && self.saved_scenes().is_empty() {
                "Save a lighting scene in Chroma Studio first."
            } else {
                "Connect a compatible lighting device and check the selected scene."
            }
            .into();
            skipped.extend(
                ready
                    .into_values()
                    .map(|(_, n)| (n, "No compatible layers in this timeline.")),
            );
            self.report_lights(key, skipped);
            return;
        };
        let mut start = Instant::now();
        if !ready.is_empty() {
            let show = self
                .desk
                .room_timelines()
                .get(&name)
                .and_then(|t| self.wifi.shortcut_show(&name, t));
            for (id, (ticket, label)) in ready {
                let Some(s) = &show else {
                    skipped.push((label, "No compatible layers in this timeline."));
                    continue;
                };
                if let Some(grant) = self.shortcuts.room.0.get(&key)
                    && self
                        .wifi
                        .controlled_light(id)
                        .is_some_and(|c| c.shortcut_play(ticket, s, &grant.permit))
                {
                    start = s.start(start);
                    self.msg = trf!("Playing “{0}”", name);
                } else {
                    skipped.push((label, SKIP));
                }
            }
        }
        if !targets.is_empty() {
            self.start_scene_at(name, targets, false, start);
        }
        self.report_lights(key, skipped);
    }
}

#[derive(Default)]
pub(super) struct Levels {
    turns: BTreeMap<Instance, Level>,
    skipped: BTreeMap<Chord, Vec<(String, &'static str)>>,
}

struct Level {
    ticket: u64,
    name: String,
    keys: BTreeSet<Chord>,
    turns: Turns,
}

impl Levels {
    pub(super) fn push(&mut self, key: Chord, action: backlight::Action, press: Press) {
        self.skipped.insert(key, press.skipped);
        for (id, (ticket, name)) in press.ready {
            let level = self.turns.entry(id).or_insert_with(|| Level {
                ticket,
                name,
                keys: Default::default(),
                turns: Default::default(),
            });
            // A stream replacement during a burst invalidates that burst
            // for this lamp alone. Never add a notch to its replacement.
            if level.ticket == ticket && level.turns.push(action) {
                level.keys.insert(key);
            }
        }
    }

    pub(super) fn flush(mut self, app: &mut App, start: Instant) {
        for (id, level) in self.turns {
            let permits = level
                .keys
                .iter()
                .map(|key| {
                    app.shortcuts
                        .room
                        .0
                        .get(key)
                        .filter(|grant| grant.since <= start && grant.lights.contains(&id))
                        .map(|grant| &grant.permit)
                })
                .collect::<Option<Vec<_>>>();
            let sent = !app.hardware.lighting_disabled
                && permits.is_some_and(|p| {
                    app.wifi
                        .controlled_light(id)
                        .is_some_and(|c| c.shortcut_brightness(level.ticket, level.turns, &p))
                });
            if !sent {
                for key in level.keys {
                    self.skipped
                        .entry(key)
                        .or_default()
                        .push((level.name.clone(), SKIP));
                }
            }
        }
        for (key, skipped) in self.skipped {
            app.report_lights(key, skipped);
        }
    }
}
