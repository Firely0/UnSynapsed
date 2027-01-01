//! Resolve the current profile, library and foreground at dispatch time.
use super::*;
use crate::studio::{Layer, Output, Program, Timeline};
use anyhow::{Context as _, Result, ensure};

fn quick(l: Light) -> Result<Program> {
    let effect = config::Quick::for_light(l)
        .filter(|q| q.available())
        .context("Review changed or unavailable actions.")?;
    let Some(kind) = effect.layer.filter(|_| l.effect != 2 || l.random) else {
        return Ok(Program::Preset(l));
    };
    let length = match l.speed {
        1 => 6000,
        3 => 2000,
        _ => 4000,
    };
    let mut layer = Layer::new(kind, length);
    layer.reverse = l.reverse;
    layer.angle = 90;
    if matches!(l.effect, 6 | 9 | 11) {
        layer.stops = [(0, l.rgb), (500, l.alt), (1000, l.rgb)].into();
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
    let t = Timeline {
        level: l.brightness(),
        length,
        layers: vec![layer],
        ..Default::default()
    };
    t.validate()?;
    Ok(Program::Layers(t))
}

#[derive(Clone, Copy)]
pub(super) enum EventInput {
    Pause,
    Local,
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
    pub(super) fn stand_link(&self, key: Chord, id: &str) -> Option<&Link> {
        let link = self
            .global_links()
            .iter()
            .find(|l| l.enabled && l.chord == key)?;
        (eligible(&link.action)
            && hash(link).as_deref() == Some(id)
            && self.available_chords().contains(&key))
        .then_some(link)
    }
    pub(super) fn stand_shortcut(&self, key: Chord, id: &str) -> Option<&Destination> {
        self.stand_link(key, id).map(|link| &link.action)
    }
    pub(super) fn stand_game(&self, id: &str, p: &Launch) -> Option<&crate::games::Game> {
        let Launch::Program { file, .. } = p else {
            return None;
        };
        let g = self.game_links().get(id)?;
        (!g.removed && crate::programs::same_path(file, g.program.as_deref()?)).then_some(g)
    }
    fn stand_macro(&mut self, time: Instant, window: &Window, origin: Origin) -> Result<()> {
        ensure!(window.focused(), "The active window changed.");
        ensure!(
            self.shortcuts.playing.is_none(),
            "Another macro is already playing."
        );
        let source = origin.sequence()?;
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
            source.map_or_else(Default::default, |(n, _)| self.macro_devices(n, time));
        self.shortcuts.stand.playback = Some(origin);
        Ok(())
    }
    fn launch_from_stand(&mut self, ctx: &Context, time: Instant, target: Launch) -> Result<()> {
        let source = self.shortcuts.stand.approval();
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
                self.launch_from_stand(ctx, t.time.instant(), p)?;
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
                self.stand_macro(
                    t.time.instant(),
                    target,
                    self.stand_origin(t.event, &t.action)?,
                )?;
            }
            Action::Macro(..) => self.stand_macro(
                t.time.instant(),
                window()?,
                self.stand_origin(t.event, &t.action)?,
            )?,
            Action::Shortcut(chord, ref id) => {
                let d = self
                    .stand_shortcut(chord, id)
                    .cloned()
                    .context("The shortcut changed. Select it again.")?;
                match d {
                    Destination::Launch(target) => {
                        self.launch_from_stand(ctx, t.time.instant(), target)?
                    }
                    Destination::Macro {
                        method: Playback::Once,
                        ..
                    } => self.stand_macro(
                        t.time.instant(),
                        window()?,
                        self.stand_origin(t.event, &t.action)?,
                    )?,
                    Destination::Local(local) => {
                        let target =
                            self.stand_input(window()?, t.time.instant(), EventInput::Local)?;
                        let source = Initiator::Stand(self.stand_origin(t.event, &t.action)?);
                        self.run_local_shortcut(*local, source, t.time, Some(&target))?;
                    }
                    other => {
                        let target =
                            if matches!(other, Destination::Macro { .. } | Destination::Text(_)) {
                                ensure!(
                                    self.shortcuts.playing.is_none(),
                                    "Another macro is playing."
                                );
                                Some(self.stand_input(
                                    window()?,
                                    t.time.instant(),
                                    EventInput::Text,
                                )?)
                            } else {
                                None
                            };
                        self.run_shortcut(
                            ctx,
                            chord,
                            other,
                            DevicePress::Stand(t.time),
                            target.as_ref(),
                        );
                    }
                }
            }
            ref a @ (Action::Endpoint(..) | Action::Restore) => {
                if let Some(flow) = t.kind.flow() {
                    self.shortcuts.stand.audio.route(ctx, flow, t.event, a)
                }
            }
            Action::Quick { light, sync } => {
                let p = quick(light)?;
                let stand = Output::model(PID);
                ensure!(
                    self.scene_ready()
                        && self.can_play_target(stand)
                        && self.scene_supported(&p, stand),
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
                        && self.can_play_target(output)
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
    for effect in config::Quick::choices().map(|q| q.id).chain([0, 9]) {
        let p = quick(Light {
            effect,
            ..Default::default()
        })
        .unwrap();
        if let Program::Layers(t) = p {
            t.validate().unwrap()
        }
    }
    for effect in [5, 7, 12, 255] {
        assert!(
            quick(Light {
                effect,
                ..Default::default()
            })
            .is_err()
        );
    }
}

#[cfg(test)]
#[test]
fn stand_starlight_plays_the_selected_palette_speed_and_level() {
    for (speed, ms) in [(1, 6000), (2, 4000), (3, 2000)] {
        let light = Light {
            effect: 11,
            level: 68,
            speed,
            ..Default::default()
        };
        let Program::Layers(t) = quick(light).unwrap() else {
            panic!("expected local playback")
        };
        assert_eq!((t.length, t.level), (ms, 68));
        assert_eq!(t.layers[0].kind, crate::studio::Kind::Starlight);
        assert_eq!(t.layers[0].gradient(0), light.rgb);
        assert_eq!(t.layers[0].gradient(500), light.alt);
        assert!(
            (0..ms)
                .step_by(30)
                .any(|at| t.sample(at, 1, 0, None, 0.).unwrap() != [0; 3])
        );
    }
}
