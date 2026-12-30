//! One visible, explicitly armed game take. A function key starts the timer
//! only in the chosen foreground game. A change of window ends the take.
use super::{End, Movement, Recorder, Step, egui};
use crate::i18n::trf;
use crate::{controls::State, foreground::Target, hotkeys::Chord, pointer::Geometry};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};

mod scroll;
#[cfg(target_os = "linux")]
use crate::catalog::onboard::local::physical::record::{Sampler, Sources};

#[cfg(target_os = "linux")]
#[derive(Default, Debug)]
struct Wayland {
    sources: Sources,
    input: Option<Sampler>,
    wheel: scroll::Turns,
}

const TIMEOUT: Duration = Duration::from_secs(120);
#[derive(Debug)]
pub(crate) struct Take {
    pub program: Option<std::path::PathBuf>,
    pub key: Chord,
    pub record_wheel: bool,
    scroll: Option<scroll::Input>,
    #[cfg(target_os = "linux")]
    wayland: Option<Wayland>,
    pub app: String,
    keys: Vec<u8>,
    window: Option<Target>,
    previous: Option<State>,
    previous_cursor: Option<[i32; 2]>,
    start: Instant,
    trigger_at: Option<Instant>,
    delay: Duration,
    done: bool,
}

impl Take {
    pub fn arm(app: String, keys: Vec<u8>, key: Chord, seconds: u8) -> Result<Self> {
        ensure!(
            crate::programs::basename(&app).as_ref() == Some(&app),
            "Choose a linked game."
        );
        ensure!(
            key.mods == 0 && key.valid(),
            "Choose a free function key as the recording shortcut."
        );
        ensure!(
            keys.len() <= 16 && !keys.contains(&key.usage) && !keys.contains(&41),
            "The recording key and Escape cannot be game controls."
        );
        ensure!(
            keys.iter()
                .enumerate()
                .all(|(i, k)| !keys[..i].contains(k)
                    && crate::catalog::onboard::output::supports(*k)),
            "Choose distinct supported game controls."
        );
        Ok(Self {
            program: None,
            record_wheel: false,
            scroll: None,
            #[cfg(target_os = "linux")]
            wayland: None,
            app,
            keys,
            key,
            window: None,
            previous: None,
            previous_cursor: None,
            start: Instant::now(),
            trigger_at: None,
            delay: Duration::from_secs(u64::from(seconds.min(5))),
            done: false,
        })
    }
    #[cfg(target_os = "linux")]
    pub fn select_sources(&mut self, sources: Sources) -> Result<()> {
        ensure!(
            self.program.as_ref().is_some_and(|path| path.is_absolute()),
            "Choose the game executable in Linked Games"
        );
        sources.validate(&self.keys, self.record_wheel)?;
        self.wayland = Some(Wayland {
            sources,
            ..Default::default()
        });
        Ok(())
    }
    #[cfg(target_os = "linux")]
    pub fn sources_ready(
        &self,
        present: impl Fn(crate::catalog::units::Unit, bool) -> bool,
    ) -> bool {
        self.wayland.as_ref().is_none_or(|w| {
            (self.keys.is_empty() || w.sources.keys.is_some_and(|u| present(u, false)))
                && w.sources.mouse.is_none_or(|u| present(u, true))
        })
    }
    pub fn stop_trigger(&self) -> Option<(Chord, Instant)> {
        self.trigger_at.map(|at| (self.key, at))
    }

    pub fn trigger(&mut self, active: Option<(Target, Instant)>) {
        if self.window.is_some() {
            self.done = true;
        } else if let Some((target, at)) = active
            && at >= self.start
            && target.app.eq_ignore_ascii_case(&self.app)
            && self
                .program
                .as_deref()
                .is_none_or(|p| target.matches_program(p))
        {
            // Start the countdown now. Match a later stop to the original
            // press even when both taps were waiting in the native queue.
            self.trigger_at = Some(at);
            self.window = Some(target);
            self.start = Instant::now();
        }
    }
    pub fn active(&self) -> bool {
        self.window.is_some()
    }
    pub fn status(&self) -> String {
        let elapsed = self.start.elapsed();
        if self.window.is_none() {
            return trf!("Focus {0} and press {1}", self.app, self.key.label());
        }
        if elapsed < self.delay {
            return trf!("Recording in {0}…", (self.delay - elapsed).as_secs() + 1);
        }
        trf!(
            "REC  ·  {0}s  ·  {1} to stop",
            elapsed.saturating_sub(self.delay).as_secs(),
            self.key.label()
        )
    }
    fn ready(&self, window: Option<&Target>, now: Instant) -> bool {
        !self.done
            && now.saturating_duration_since(self.start) < TIMEOUT
            && (self.window.is_none() || self.window.as_ref() == window)
    }
    fn check(&self, r: &mut Recorder, window: Option<&Target>, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.start);
        r.started_ms = Some(0);
        r.clock(if self.active() {
            elapsed.saturating_sub(self.delay).as_millis() as u64
        } else {
            0
        });
        if self.ready(window, now) {
            return true;
        }
        r.outcome.reason = if self.done {
            End::Shortcut
        } else if elapsed >= TIMEOUT {
            End::Timeout
        } else {
            End::Focus
        };
        false
    }
    fn read(&mut self) -> Result<State> {
        #[cfg(target_os = "linux")]
        if crate::foreground::LINUX_SESSION.wayland {
            let w = self
                .wayland
                .as_mut()
                .context("Select controls to record.")?;
            let window = self.window.as_ref().context("Game window closed")?;
            if w.input.is_none() {
                w.input = Some(Sampler::open(
                    window,
                    w.sources,
                    &self.keys,
                    self.record_wheel,
                )?);
            }
            return w
                .input
                .as_ref()
                .context("Game window closed")?
                .sample_timed(|horizontal, delta, unit, at| {
                    w.wheel.add(horizontal, delta, unit, at);
                });
        }
        if self.record_wheel && self.scroll.is_none() {
            self.scroll = Some(scroll::Input::open(
                self.window.as_ref().context("Game window closed")?,
            )?);
        }
        crate::controls::read(&self.keys, true)
    }
    fn pulses(&mut self) -> Result<Vec<scroll::Pulse>> {
        #[cfg(target_os = "linux")]
        if let Some(w) = &mut self.wayland {
            return w.wheel.take(None);
        }
        self.scroll
            .as_mut()
            .map_or_else(|| Ok(Vec::new()), scroll::Input::take)
    }
    pub fn poll(
        &mut self,
        r: &mut Recorder,
        steps: &mut Vec<Step>,
        tracking: Movement,
    ) -> Result<bool> {
        let now = Instant::now();
        if !self.active() {
            return Ok(self.check(r, None, now));
        }
        if !self.check(r, crate::foreground::target().as_ref(), now) {
            return Ok(false);
        }
        let elapsed = now.duration_since(self.start);
        if elapsed < self.delay {
            #[cfg(target_os = "linux")]
            if self.wayland.is_some()
                && tracking != Movement::Off
                && self.delay - elapsed < Duration::from_millis(350)
            {
                // Ask for the next sample without retaining anything from the countdown.
                let _ = crate::pointer::current();
            }
            return Ok(true);
        }
        let geometry = if tracking == Movement::Off {
            None
        } else {
            match crate::pointer::current() {
                Ok(g) => Some(g),
                #[cfg(target_os = "linux")]
                Err(_)
                    if self.wayland.is_some()
                        && self.previous.is_none()
                        && elapsed - self.delay < Duration::from_millis(450) =>
                {
                    return Ok(true);
                }
                #[cfg(target_os = "linux")]
                Err(_) if self.wayland.is_some() => anyhow::bail!(
                    "No pointer position. Check Wayland pointer support or turn off movement recording."
                ),
                Err(e) => return Err(e),
            }
        };
        let state = self.read()?;
        if !self.check(r, crate::foreground::target().as_ref(), Instant::now()) {
            return Ok(false);
        }
        if self.record_wheel && !state.cancel {
            let pulses = self.pulses()?;
            if !pulses.is_empty()
                && (!self.check(r, crate::foreground::target().as_ref(), Instant::now())
                    || !Self::detents(r, steps, pulses))
            {
                return Ok(false);
            }
        }
        self.append(r, steps, tracking, state, geometry)
    }

    fn detents(r: &mut Recorder, steps: &mut Vec<Step>, pulses: Vec<scroll::Pulse>) -> bool {
        let now = r.now_ms;
        let accepted = pulses.into_iter().all(|pulse| {
            r.clock(now.saturating_sub(pulse.age));
            r.push(steps, pulse.step)
        });
        r.clock(now);
        accepted
    }
    fn append(
        &mut self,
        r: &mut Recorder,
        steps: &mut Vec<Step>,
        tracking: Movement,
        state: State,
        geometry: Option<Geometry>,
    ) -> Result<bool> {
        if state.cancel {
            r.outcome.reason = End::Escape;
            return Ok(false);
        }
        if let Some(g) = geometry {
            #[cfg(target_os = "linux")]
            let [ox, oy] = g.origin;
            #[cfg(not(target_os = "linux"))]
            let [ox, oy] = [0, 0];
            let screen = egui::Rect::from_min_size(
                egui::pos2(ox as f32, oy as f32),
                egui::vec2(g.screen[0] as f32, g.screen[1] as f32),
            );
            if r.display
                .replace((screen, 1.))
                .is_some_and(|(previous, _)| previous != screen)
            {
                r.outcome.reason = End::Display;
                return Ok(false);
            }
            let [x, y] = g.cursor;
            let p = egui::pos2(x as f32, y as f32);
            let [left, top, width, height] = match tracking {
                Movement::Screen | Movement::StartPoint => [0, 0, g.screen[0], g.screen[1]],
                _ => g.window,
            };
            ensure!(
                width > 1 && height > 1,
                "Cannot locate the selected game window."
            );
            let area = egui::Rect::from_min_size(
                egui::pos2(left as f32, top as f32),
                egui::vec2((width - 1) as f32, (height - 1) as f32),
            );
            ensure!(
                area.contains(p),
                "Pointer left the selected recording area."
            );
            r.origin.get_or_insert(p);
            let prior = self.previous_cursor;
            if prior != Some(g.cursor)
                && (prior.is_none()
                    || r.motion_ms
                        .is_none_or(|at| r.now_ms.saturating_sub(at) >= 16))
            {
                if !r.moved(steps, tracking, Some(area), p, 1.) {
                    return Ok(false);
                }
                self.previous_cursor = Some(g.cursor);
            }
        } else {
            (tracking == Movement::Off)
                .then_some(())
                .context("Missing recording coordinates")?;
        }
        // Do not include controls already held during the countdown.
        let Some(old) = self.previous.replace(state) else {
            return Ok(true);
        };
        for (i, &usage) in self.keys.iter().enumerate() {
            let bit = 1 << i;
            if (old.keys ^ state.keys) & bit != 0 && !r.key(usage, state.keys & bit != 0, steps) {
                return Ok(false);
            }
        }
        let mask = (r.buttons | (!old.buttons & state.buttons)) & state.buttons;
        if r.buttons != mask {
            if !r.push(steps, Step::Buttons(mask)) {
                return Ok(false);
            }
            r.buttons = mask;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target(window: u64) -> Target {
        Target {
            app: "Arena".into(),
            window,
        }
    }
    fn take() -> Take {
        Take::arm("arena".into(), vec![26], Chord { usage: 67, mods: 0 }, 0).unwrap()
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn selecting_a_device_does_not_open_it_or_authorize_a_game_by_basename() {
        let mut take = take();
        let sources = Sources {
            keys: Some(crate::catalog::units::Unit::new(0x0228, b"board", 1)),
            mouse: None,
        };
        assert!(take.select_sources(sources).is_err());
        take.program = Some("arena".into());
        assert!(take.select_sources(sources).is_err());
        take.program = Some("/games/arena".into());
        take.select_sources(sources).unwrap();
        assert!(take.sources_ready(|u, mouse| !mouse && Some(u) == sources.keys));
        let replacement = crate::catalog::units::Unit::new(0x0228, b"board", 2);
        assert!(!take.sources_ready(|u, _| u == replacement));
        let w = take.wayland.as_mut().unwrap();
        assert!(w.input.is_none());
        use scroll::Pulse;
        w.wheel.add(true, 60, 120, 9);
        w.wheel.add(false, 2, 1, 22);
        w.wheel.add(true, 60, 120, 25);
        assert_eq!(
            take.pulses().unwrap(),
            vec![
                Pulse {
                    step: Step::Wheel(true),
                    age: 3
                },
                Pulse {
                    step: Step::Wheel(true),
                    age: 3
                },
                Pulse {
                    step: Step::HorizontalWheel(true),
                    age: 0
                }
            ]
        );
    }
    #[test]
    fn stop_is_armed_by_the_original_game_press_even_during_countdown() {
        let mut t = take();
        t.delay = Duration::from_secs(3);
        let armed = t.start;
        t.trigger(Some((target(1), armed - Duration::from_millis(1))));
        assert!(!t.active());
        t.trigger(None);
        assert!(t.stop_trigger().is_none());
        t.trigger(Some((target(1), armed)));
        assert_eq!(t.stop_trigger(), Some((t.key, armed)));
        t.trigger(None);
        assert!(!t.ready(Some(&target(1)), Instant::now()));
    }

    #[test]
    fn the_trigger_requires_the_selected_game_and_tracks_its_window() {
        let mut t = take();
        t.trigger(Some((
            Target {
                app: "Other".into(),
                window: 2,
            },
            Instant::now(),
        )));
        assert!(!t.active());
        t.trigger(Some((target(1), Instant::now())));
        assert!(t.ready(Some(&target(1)), Instant::now()));
        assert!(!t.ready(Some(&target(2)), Instant::now()));
        assert!(!t.ready(None, Instant::now()));
        assert!(!t.ready(Some(&target(1)), t.start + TIMEOUT));
        t.trigger(None);
        assert!(!t.ready(Some(&target(1)), Instant::now()));
    }
    #[test]
    fn game_take_ignores_existing_holds_and_balances_selected_controls() -> Result<()> {
        let mut t = take();
        let mut r = Recorder::new(3);
        let mut steps = vec![];
        for (keys, buttons, cancel) in [
            (1, 1, false),
            (0, 0, false),
            (1, 0, false),
            (1, 2, false),
            (0, 1, true),
        ] {
            assert_eq!(
                t.append(
                    &mut r,
                    &mut steps,
                    Movement::Off,
                    State {
                        keys,
                        buttons,
                        cancel
                    },
                    None
                )?,
                !cancel
            );
        }
        r.stop(&mut steps);
        assert_eq!(
            steps,
            [
                Step::Down(26),
                Step::Buttons(2),
                Step::Up(26),
                Step::Buttons(0)
            ]
        );
        Ok(())
    }
    #[test]
    fn multiple_game_detents_keep_their_intervals_and_never_precede_the_last_key() {
        use scroll::Pulse;
        let mut r = Recorder::default();
        let mut steps = vec![];
        r.clock(120);
        assert!(r.key(4, true, &mut steps));
        r.clock(200);
        assert!(Take::detents(
            &mut r,
            &mut steps,
            vec![
                Pulse {
                    step: Step::Wheel(true),
                    age: 155
                },
                Pulse {
                    step: Step::Wheel(false),
                    age: 34
                },
                Pulse {
                    step: Step::HorizontalWheel(true),
                    age: 15
                }
            ]
        ));
        assert!(r.key(4, false, &mut steps));
        assert_eq!(
            steps,
            [
                Step::Down(4),
                Step::Wheel(true),
                Step::Delay(46),
                Step::Wheel(false),
                Step::Delay(19),
                Step::HorizontalWheel(true),
                Step::Delay(15),
                Step::Up(4),
            ]
        );
    }

    #[test]
    fn game_stop_reports_distinguish_timeout_window_change_and_shortcut() {
        let mut t = take();
        let mut r = Recorder::default();
        let at = t.start;
        assert!(!t.check(&mut r, None, at + TIMEOUT));
        assert_eq!(r.outcome.reason, End::Timeout);
        t.trigger(Some((target(1), at)));
        let now = t.start + t.delay + Duration::from_millis(123);
        assert!(!t.check(&mut r, Some(&target(2)), now));
        assert_eq!(r.outcome.reason, End::Focus);
        assert_eq!(r.outcome.elapsed, 123);
        t.trigger(None);
        assert!(!t.check(&mut r, Some(&target(1)), now));
        assert_eq!(r.outcome.reason, End::Shortcut);
    }

    #[test]
    fn game_movements_keep_the_initial_position_as_the_origin() -> Result<()> {
        let mut t = take();
        let mut r = Recorder::new(3);
        let mut steps = vec![];
        for (time, x) in [(0, 300), (5, 150), (17, 150), (37, 750)] {
            r.now_ms = time;
            t.append(
                &mut r,
                &mut steps,
                Movement::StartPoint,
                State::default(),
                Some(Geometry {
                    #[cfg(target_os = "linux")]
                    origin: [0; 2],
                    screen: [1920, 1080],
                    window: [20, 20, 1120, 900],
                    cursor: [x, 65],
                }),
            )?;
        }
        assert_eq!(
            steps,
            [
                Step::Offset(0, 0),
                Step::Delay(17),
                Step::Offset(-150, 0),
                Step::Delay(20),
                Step::Offset(450, 0)
            ]
        );
        Ok(())
    }
}
