//! Resolve the current profile, library and foreground at dispatch time.
use super::*;
use crate::studio::{Kind as Effect, Layer, Output, Program, Timeline};
use anyhow::{Context as _, Result, ensure};

fn quick(l: Light) -> Program {
    if l.effect <= 3 && !l.random {
        return Program::Preset(l);
    }
    let kind = match l.effect {
        2 | 6 => Effect::Breathing,
        4 => Effect::Wave,
        8 => Effect::Fire,
        11 => Effect::Starlight,
        10 => Effect::Audio,
        _ => Effect::Static,
    };
    let length = match l.speed {
        1 => 6000,
        3 => 2000,
        _ => 4000,
    };
    let mut layer = Layer::new(kind, length);
    layer.reverse = l.reverse;
    layer.angle = 90;
    if l.effect == 11 {
        layer.stops = [(0, l.rgb), (500, l.alt), (1000, l.rgb)].into();
    }
    if l.effect == 6 {
        layer.stops = [(0, l.rgb), (500, l.alt), (1000, l.rgb)].into()
    }
    if l.effect == 2 {
        layer.stops = [(0, l.rgb), (1000, l.rgb)].into();
        layer.quick = Some(crate::studio::quick::Live {
            rate: Default::default(),
            random: l.random,
            argb_fps: None,
            screen: None,
        });
    }
    Program::Layers(Timeline {
        level: l.brightness(),
        length,
        layers: vec![layer],
        positions: Default::default(),
        extents: Default::default(),
        ambient: None,
    })
}

#[derive(Clone, Copy)]
pub(super) enum EventInput {
    Pause,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Macro([u8; 32]),
    Text,
}

impl App {
    fn stand_input(
        &self,
        window: &Window,
        _at: Instant,
        _request: EventInput,
    ) -> Result<playback::Target> {
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session() {
            return self.wayland_stand_input(window, _at, _request);
        }
        Ok(playback::Target::Window(window.clone()))
    }
    pub(super) fn stand_shortcut(&self, key: Chord, id: &str) -> Option<&Destination> {
        let link = self
            .global_links()
            .iter()
            .find(|l| l.enabled && l.chord == key)?;
        (eligible(&link.action)
            && hash(link).as_deref() == Some(id)
            && self.available_chords().contains(&key))
        .then_some(&link.action)
    }
    pub(super) fn stand_game(&self, id: &str, p: &Launch) -> Option<&crate::games::Game> {
        let Launch::Program { file, .. } = p else {
            return None;
        };
        let g = self.game_links().get(id)?;
        (!g.removed && crate::programs::same_path(file, g.program.as_deref()?)).then_some(g)
    }
    fn stand_macro(
        &mut self,
        time: Instant,
        window: &Window,
        source: Option<(&str, [u8; 32])>,
    ) -> Result<()> {
        ensure!(window.focused(), "The active window changed.");
        ensure!(
            self.shortcuts.playing.is_none(),
            "Another macro is already playing."
        );
        let target = self.stand_input(
            window,
            time,
            source.map_or(EventInput::Pause, |(_, h)| EventInput::Macro(h)),
        )?;
        let pause = Sequence {
            name: "Pause game".into(),
            steps: vec![Step::Down(41), Step::Delay(32), Step::Up(41)],
        };
        let (library, name, approved) = if let Some((n, h)) = source {
            (self.library.macros.as_slice(), n, h)
        } else {
            let library = std::slice::from_ref(&pause);
            (
                library,
                pause.name.as_str(),
                playback::revision(&pause.name, library)?,
            )
        };
        let triggers = self
            .global_links()
            .iter()
            .filter(|l| l.enabled)
            .map(|l| l.chord)
            .collect::<Vec<_>>();
        self.shortcuts.playing = Some(playback::Session::on_event(
            playback::Shortcut {
                target: Some(&target),
                name,
                library,
                approved,
                triggers: &triggers,
                method: Playback::Once,
            },
            &self.shortcuts.writer,
            &self.wake,
        )?);
        self.shortcuts.devices =
            source.map_or_else(Default::default, |(n, _)| self.macro_devices(n));
        Ok(())
    }
    fn launch_from_stand(&mut self, ctx: &Context, time: Instant, target: Launch) -> Result<()> {
        let source = self.shortcuts.stand.launch_approval();
        self.shortcuts
            .launching
            .start(ctx, time, target, Some(source))
    }
    pub(super) fn perform_stand(&mut self, ctx: &Context, t: Task) -> Result<()> {
        let window = || {
            t.window
                .as_ref()
                .filter(|w| w.focused())
                .context("The active application changed.")
        };
        match t.action {
            Action::Quick { .. } | Action::Scene(_) if self.hardware.lighting_paused(PID) => {}
            Action::Game(id, p) => {
                self.stand_game(&id, &p)
                    .context("The linked game changed. Review this action.")?;
                self.launch_from_stand(ctx, t.time, p)?;
            }
            Action::Pause => {
                let rules = self.stand_rules();
                let game = rules
                    .actions(StandEvent::Lift)
                    .find_map(|(_, a)| match a {
                        Action::Game(id, p @ Launch::Program { file, .. })
                            if self.stand_game(id, p).is_some() =>
                        {
                            Some(file)
                        }
                        _ => None,
                    })
                    .context("Link the game again.")?;
                let target = window()?;
                ensure!(
                    target.matches_program(game),
                    "The linked game is not in front. Pause skipped."
                );
                self.stand_macro(t.time, target, None)?;
            }
            Action::Macro(name, revision) => {
                self.stand_macro(t.time, window()?, Some((&name, revision)))?
            }
            Action::Shortcut(chord, id) => {
                let d = self
                    .stand_shortcut(chord, &id)
                    .cloned()
                    .context("The shortcut changed. Select it again.")?;
                match d {
                    Destination::Launch(target) => self.launch_from_stand(ctx, t.time, target)?,
                    Destination::Macro {
                        name,
                        revision,
                        method: Playback::Once,
                    } => self.stand_macro(t.time, window()?, Some((&name, revision)))?,
                    other => {
                        let target =
                            if matches!(other, Destination::Macro { .. } | Destination::Text(_)) {
                                ensure!(
                                    self.shortcuts.playing.is_none(),
                                    "Another macro is playing."
                                );
                                Some(self.stand_input(window()?, t.time, EventInput::Text)?)
                            } else {
                                None
                            };
                        self.run_shortcut(ctx, chord, other, t.time, target.as_ref());
                    }
                }
            }
            ref a @ (Action::Endpoint(..) | Action::Restore) => {
                if let Some(flow) = t.kind.flow() {
                    self.shortcuts.stand.audio.route(ctx, flow, t.event, a)
                }
            }
            Action::Quick { light, sync } => {
                let p = quick(light);
                let stand = Output::model(PID);
                ensure!(
                    self.scene_ready() && self.scene_supported(&p, stand),
                    "Read the stand lighting zones before playing this effect."
                );
                let mut targets = BTreeMap::from([(stand, p.clone())]);
                if sync {
                    targets.extend(
                        self.scene_outputs()
                            .into_iter()
                            .filter(|&k| self.can_play_target(k) && self.scene_supported(&p, k))
                            .map(|k| (k, p.clone())),
                    );
                }
                self.start_scene(config::effect_name(light.effect).to_owned(), targets, false);
            }
            Action::Scene(name) => {
                let output = Output::model(PID);
                ensure!(
                    self.scene_ready()
                        && self
                            .room_scenes()
                            .get(&name)
                            .is_some_and(|p| self.scene_supported(p, output)),
                    "Review the saved scene or reconnect the stand."
                );
                self.play_profile_scene(output, name)
            }
        }
        Ok(())
    }
}
#[cfg(test)]
#[test]
fn stand_effects_have_playable_parameters() {
    for effect in [0, 1, 2, 3, 4, 6, 8, 10, 11] {
        let p = quick(Light {
            effect,
            ..Default::default()
        });
        if let Program::Layers(t) = p {
            t.validate().unwrap()
        }
    }
}
