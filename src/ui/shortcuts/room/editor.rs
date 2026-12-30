//! Attachment choices exist only in the current editor and only take
//! effect after Save succeeds, even if the shortcut itself was unchanged.
use super::*;
use crate::studio::Output;
const SETTINGS: &str = "Turn on override and color lighting, raise brightness above zero and turn off Chroma Link for each light.";

#[derive(Default)]
pub(in crate::ui::shortcuts) struct Edit {
    pub(super) binding: Option<Link>,
    pub(super) lights: BTreeSet<Instance>,
}

pub(super) fn unavailable(control: &Control, brightness: bool) -> Option<&'static str> {
    if control.stopping() {
        Some("Restoring normal mode…")
    } else if control.screen().is_some() {
        Some("Ambient")
    } else if control.game_link().is_some_and(wifi::GameLink::enabled) {
        Some("Chroma Link")
    } else if control.waiting {
        Some("Waiting for the light…")
    } else if control.stream_ticket().is_none() {
        Some(SETTINGS)
    } else if brightness && control.playing.is_none() {
        Some("Start streaming")
    } else {
        None
    }
}

impl Edit {
    pub(in crate::ui::shortcuts) fn draw(
        &mut self,
        app: &App,
        ui: &mut Ui,
        chord: Chord,
        action: Option<&Destination>,
    ) -> Id {
        let mut scope = Id::new(("shortcut", chord.usage, chord.mods));
        let Some(action @ (Destination::Room(_) | Destination::GlobalBrightness(_))) = action
        else {
            *self = Self::default();
            return scope;
        };
        let link = Link {
            chord,
            enabled: true,
            action: action.clone(),
        };
        scope = scope.with(format!("{action:?}"));
        if self.binding.as_ref() != Some(&link) {
            self.lights = app
                .shortcuts
                .room
                .0
                .get(&chord)
                .filter(|g| g.link == link)
                .map(|g| g.lights.clone())
                .unwrap_or_default();
            self.binding = Some(link);
        }
        let brightness = matches!(action, Destination::GlobalBrightness(_));
        let compatible = match action {
            Destination::Room(studio::Choose::Specific(name)) => app
                .timelines()
                .get(name)
                .is_some_and(wifi::room::compatible),
            Destination::Room(_) => app.timelines().values().any(wifi::room::compatible),
            _ => true,
        };
        self.lights
            .retain(|id| app.wifi.controlled_lights().any(|c| c.instance() == *id));
        ui.separator();
        ui.label(tr("Wi-Fi lights"));
        caption(ui, tr(SESSION));
        if !compatible {
            caption(ui, tr("No compatible layers in this timeline."));
        }
        if app.hardware.lighting_disabled {
            caption(ui, tr(crate::catalog::scenes::MANAGEMENT_DISABLED));
        }
        let mut available = BTreeSet::new();
        for c in app.wifi.controlled_lights() {
            let id = c.instance();
            let mut checked = self.lights.contains(&id);
            let label = format!(
                "{} · {} · {}",
                app.wifi.lights.label(c.light),
                c.light.suffix(),
                c.light.ip
            );
            let reason = unavailable(c, brightness);
            let usable = compatible && !app.hardware.lighting_disabled && reason.is_none();
            if usable {
                available.insert(id);
            }
            scope = scope.with((id, &label, c.stream_ticket(), usable));
            ui.push_id((id, usable), |ui| {
                if ui
                    .add_enabled(checked || usable, Checkbox::new(&mut checked, label))
                    .changed()
                {
                    if checked {
                        self.lights.insert(id);
                    } else {
                        self.lights.remove(&id);
                    }
                }
                if let Some(reason) = reason {
                    caption(ui, tr(reason));
                }
            });
        }
        if app.wifi.controlled_lights().next().is_none() {
            caption(ui, tr(SETTINGS));
        }
        caption(ui, tr(SKIP));
        let ready = self
            .lights
            .intersection(&available)
            .copied()
            .collect::<BTreeSet<_>>();
        effective(app, ui, action, &ready, scope.with(&self.lights))
    }
}

fn effective(
    app: &App,
    ui: &mut Ui,
    action: &Destination,
    ready: &BTreeSet<Instance>,
    mut scope: Id,
) -> Id {
    let mut names = Vec::new();
    let mut include = !ready.is_empty();
    if let Destination::Room(choice) = action {
        let current = title(
            app.wifi
                .controlled_lights()
                .filter(|c| ready.contains(&c.instance())),
        );
        if let Some((name, targets)) = app.shortcut_scene(choice, include, current) {
            scope = scope.with(&name);
            ui.label(format!("{} · {name}", tr("Lighting")));
            names.extend(targets.keys().map(|o| studio::output_name(*o).to_owned()));
            include &= app
                .timelines()
                .get(&name)
                .is_some_and(wifi::room::compatible);
        } else {
            include = false;
        }
    } else {
        let targets = app.brightness_targets();
        if let Some((pid, ..)) = targets.dedicated {
            names.push(studio::output_name(Output::Mouse).to_owned());
            if route(pid).paired().is_some() {
                names.push(studio::output_name(Output::Dock).to_owned());
            }
        }
        names.extend(
            targets
                .products
                .keys()
                .map(|pid| PRODUCTS[pid].name.to_owned()),
        );
    }
    if include {
        names.extend(
            app.wifi
                .controlled_lights()
                .filter(|c| ready.contains(&c.instance()))
                .map(|c| app.wifi.lights.title(c.light)),
        );
    }
    if names.is_empty() {
        caption(ui, tr("No available Chroma lighting outputs."));
    } else {
        caption(ui, format!("{} · {}", tr("Devices"), names.join(" · ")));
    }
    scope.with(names)
}

impl App {
    /// A device or dial can reuse a saved shortcut. Show its current
    /// destinations without silently approving the other directions too.
    pub(in crate::ui::shortcuts) fn shortcut_output_preview(&self, ui: &mut Ui, l: &Link) {
        if !matches!(
            l.action,
            Destination::Room(_) | Destination::GlobalBrightness(_)
        ) {
            return;
        }
        let checked = self.shortcuts.room.0.get(&l.chord).filter(|g| g.link == *l);
        let ready = self
            .wifi
            .controlled_lights()
            .filter(|c| {
                checked.is_some_and(|g| g.lights.contains(&c.instance()))
                    && unavailable(c, matches!(l.action, Destination::GlobalBrightness(_)))
                        .is_none()
            })
            .map(Control::instance)
            .collect();
        effective(self, ui, &l.action, &ready, ui.id());
        if self.wifi.controlled_lights().next().is_some() {
            caption(
                ui,
                format!(
                    "{} · {} → {} → {}",
                    tr("Wi-Fi lights"),
                    tr("App shortcuts"),
                    tr("Global shortcuts"),
                    tr("Edit")
                ),
            );
        }
    }

    pub(in crate::ui::shortcuts) fn shortcut_lights_status(&self, ui: &mut Ui, link: &Link) {
        let Some(grant) = self
            .shortcuts
            .room
            .0
            .get(&link.chord)
            .filter(|g| g.link == *link)
        else {
            return;
        };
        for c in self
            .wifi
            .controlled_lights()
            .filter(|c| grant.lights.contains(&c.instance()))
        {
            let name = self.wifi.lights.title(c.light);
            let mut label = format!("{} · {name}", tr("Wi-Fi lights"));
            if let Some(reason) =
                unavailable(c, matches!(link.action, Destination::GlobalBrightness(_)))
            {
                label = format!("{label} · {}", tr(reason));
            }
            caption(ui, label);
        }
        for (name, reason) in &grant.skipped {
            caption(ui, trf!("Skipped    {0} · {1}", name, tr(reason)));
        }
    }
}
