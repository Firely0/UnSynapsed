//! Focused editor events and explicitly selected game controls. Never install
//! a keyboard hook or write unfinished recordings to disk.
pub(crate) mod game;
#[cfg(windows)]
pub(crate) mod windows;
use crate::bindings::{Step, key_id};
use eframe::egui::{self, Event, Key, Modifiers, PointerButton};

const LIMIT: usize = 8192;

// Message and scroll timestamps can wrap. A future or stale timestamp
// cannot justify moving an action outside the current take.
fn age_ms(now: u32, posted: u32) -> u64 {
    u64::try_from(now.wrapping_sub(posted) as i32).unwrap_or_default()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum End {
    #[default]
    Manual,
    Escape,
    Shortcut,
    Focus,
    Display,
    Capacity,
    Overflow,
    Timeout,
    Failed(String),
}

#[derive(Debug, Default)]
pub(crate) struct Outcome {
    pub reason: End,
    pub released: bool,
    pub shortened: bool,
    pub elapsed: u64,
}

impl Outcome {
    pub fn complete(&self) -> bool {
        matches!(self.reason, End::Manual | End::Escape | End::Shortcut)
            && !self.shortened
            && !self.released
    }
}

/// Absolute events can be stored onboard. Foreground and start-point events
/// retain their reference frame for the local player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Movement {
    #[default]
    Off,
    Screen,
    Foreground,
    StartPoint,
    Window,
}

impl Movement {
    fn area(self, input: &egui::InputState) -> Option<egui::Rect> {
        match self {
            Self::Off => None,
            Self::Window | Self::Foreground | Self::StartPoint => Some(input.viewport_rect()),
            Self::Screen => {
                let viewport = input.viewport();
                let origin = viewport.inner_rect?.min;
                Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO - origin.to_vec2(),
                    viewport.monitor_size?,
                ))
            }
        }
    }

    pub fn available(self, input: &egui::InputState) -> bool {
        self == Self::Off
            || self
                .area(input)
                .is_some_and(|area| area.is_finite() && area.intersects(input.viewport_rect()))
    }
}

fn cursor(area: egui::Rect, pos: egui::Pos2) -> Option<Step> {
    // A monitor to the left of the primary display can have negative
    // coordinates. Never wrap them into large positive cursor jumps.
    if !area.is_positive() || !area.is_finite() || !area.contains(pos) {
        return None;
    }
    let point = (pos - area.min) / area.size();
    let scale = |n: f32| (n * f32::from(u16::MAX)).round() as u16;
    Some(Step::Cursor(scale(point.x), scale(point.y)))
}

pub(crate) fn usage(key: Key) -> Option<u8> {
    // egui spells these differently from our USB usage table.
    match key {
        Key::PageUp => key_id("Page Up"),
        Key::PageDown => key_id("Page Down"),
        Key::Minus => key_id("-"),
        Key::Quote => key_id("'"),
        _ => key_id(key.name()).or_else(|| key_id(key.symbol_or_name())),
    }
}

/// The native egui backend converts the press of a clipboard shortcut
/// into an edit command. Translate just that command, never its contents.
/// Ignore menu-driven paste when there is no physical modifier.
pub(crate) fn edit_key(event: &Event, m: Modifiers) -> Option<Key> {
    match event {
        Event::Copy if m.command || m.ctrl || m.mac_cmd => Some(Key::C),
        Event::Paste(_) if m.command || m.ctrl || m.mac_cmd => Some(Key::V),
        Event::Cut if m.command || m.ctrl || m.mac_cmd => Some(Key::X),
        Event::Paste(_) if cfg!(windows) && m.shift => Some(Key::Insert),
        Event::Cut if cfg!(windows) && m.shift => Some(Key::Delete),
        _ => None,
    }
}

fn recording_events(i: &egui::InputState) -> Vec<Event> {
    let mut mods = i.modifiers;
    i.events
        .iter()
        .filter_map(|e| {
            match e {
                Event::ModifiersChanged(m) | Event::Key { modifiers: m, .. } => mods = *m,
                Event::Text(_) => return None,
                Event::Copy | Event::Paste(_) | Event::Cut => {
                    return Some(Event::Key {
                        key: edit_key(e, mods)?,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: mods,
                    });
                }
                _ => {}
            }
            Some(e.clone())
        })
        .take(LIMIT + 1)
        .collect()
}

pub(crate) fn modifier_bits(m: Modifiers) -> u8 {
    u8::from(m.ctrl)
        | (u8::from(m.shift) << 1)
        | (u8::from(m.alt) << 2)
        | (u8::from(m.mac_cmd) << 3)
}

enum Input {
    Key {
        code: u8,
        pressed: bool,
        mods: u8,
    },
    Modifiers(u8),
    Pointer(Event),
    #[cfg(windows)]
    StopShortcut(u8),
}

fn editor_events(events: Vec<Event>) -> Vec<Input> {
    let mut out = Vec::with_capacity(events.len());
    for event in events {
        match event {
            Event::Key {
                key,
                physical_key,
                pressed,
                modifiers,
                repeat: false,
            } => {
                let mods = modifier_bits(modifiers);
                if let Some(code) = usage(physical_key.unwrap_or(key)) {
                    out.push(Input::Key {
                        code,
                        pressed,
                        mods,
                    });
                } else {
                    out.push(Input::Modifiers(mods));
                }
            }
            Event::ModifiersChanged(m) | Event::Key { modifiers: m, .. } => {
                out.push(Input::Modifiers(modifier_bits(m)))
            }
            Event::PointerButton { modifiers: m, .. } | Event::MouseWheel { modifiers: m, .. } => {
                out.push(Input::Modifiers(modifier_bits(m)));
                out.push(Input::Pointer(event));
            }
            Event::PointerMoved(_) => out.push(Input::Pointer(event)),
            _ => {}
        }
    }
    out
}

#[derive(Default)]
pub struct Recorder {
    pub(crate) outcome: Outcome,
    started_ms: Option<u64>,
    display: Option<(egui::Rect, f32)>,
    wheel_lines: [f32; 2],
    shortcut: Option<crate::hotkeys::Chord>,
    take_start: usize,
    ignore_mods: u8,
    last_ms: Option<u64>,
    now_ms: u64,
    down: Vec<u8>,
    buttons: u8,
    motion_ms: Option<u64>,
    origin: Option<egui::Pos2>,
    timing: usize,
}

impl Recorder {
    pub fn new(timing: usize) -> Self {
        Self {
            timing,
            ..Self::default()
        }
    }

    pub fn with_shortcut(
        mut self,
        key: Option<crate::hotkeys::Chord>,
        at: usize,
        triggered: bool,
    ) -> Self {
        self.shortcut = key;
        self.take_start = at;
        if triggered {
            self.ignore_mods = key.map_or(0, |k| k.mods);
        }
        self
    }
    pub(crate) fn shortcut(&self) -> Option<crate::hotkeys::Chord> {
        self.shortcut
    }
    pub(crate) fn clock(&mut self, ms: u64) {
        let start = *self.started_ms.get_or_insert(ms);
        self.now_ms = ms.max(start).max(self.last_ms.unwrap_or_default());
        self.outcome.elapsed = self.now_ms.saturating_sub(start);
    }

    pub(crate) fn end(&mut self, steps: &mut Vec<Step>, reason: End) -> bool {
        self.outcome.reason = reason;
        self.stop(steps)
    }

    // If the shortcut chord arrived across several frames, only erase
    // trailing modifier presses that haven't contributed to a recorded action.
    fn finish_shortcut(&mut self, steps: &mut Vec<Step>, mods: u8) -> bool {
        while steps.len() > self.take_start {
            let Some(&Step::Down(code @ 224..=231)) = steps.last() else {
                break;
            };
            if mods & (1 << (code - 224)) == 0 {
                break;
            }
            steps.pop();
            self.down.retain(|k| *k != code);
            if steps.len() > self.take_start && matches!(steps.last(), Some(Step::Delay(_))) {
                steps.pop();
            }
        }
        self.end(steps, End::Shortcut)
    }

    // Reserve space to release every held input, even in a very large frame.
    // Fixed/random timing will replace placeholders when the take is finished.
    fn push(&mut self, steps: &mut Vec<Step>, step: Step) -> bool {
        let inside_path = steps
            .last()
            .is_some_and(|a| crate::bindings::motion::parallel(a, &step));
        let wait = self
            .last_ms
            .and_then(|at| match if inside_path { 0 } else { self.timing } {
                1 | 2 => Some(0),
                3 => None,
                _ => {
                    let ms = self.now_ms.saturating_sub(at).min(60000) as u32;
                    (ms > 0).then_some(ms)
                }
            });
        let mut releases = self.down.len() + usize::from(self.buttons != 0);
        match step {
            Step::Down(_) => releases += 1,
            Step::Up(_) => releases -= 1,
            Step::Buttons(mask) => releases = self.down.len() + usize::from(mask != 0),
            _ => {}
        }
        let reserve = if self.timing == 3 {
            releases
        } else {
            2 * releases
        };
        if steps.len() + usize::from(wait.is_some()) + 1 + reserve > LIMIT {
            self.outcome.reason = End::Capacity;
            return false;
        }
        if let Some(ms) = wait {
            if ms == 60000
                && self
                    .last_ms
                    .is_some_and(|at| self.now_ms.saturating_sub(at) > 60000)
            {
                self.outcome.shortened = true;
            }
            steps.push(Step::Delay(ms));
        }
        steps.push(step);
        self.last_ms = Some(self.now_ms);
        true
    }
    fn key(&mut self, k: u8, pressed: bool, steps: &mut Vec<Step>) -> bool {
        if pressed == self.down.contains(&k) {
            return true;
        }
        if !self.push(steps, if pressed { Step::Down(k) } else { Step::Up(k) }) {
            return false;
        }
        if pressed {
            self.down.push(k);
        } else {
            self.down.retain(|&v| v != k);
        }
        true
    }
    fn modifiers(&mut self, mask: u8, steps: &mut Vec<Step>) -> bool {
        // The recording hotkey is side-independent. Preserve the exact side
        // for every other modifier in the recorded timeline.
        self.ignore_mods &= mask | (mask >> 4);
        let ignored = self.ignore_mods | (self.ignore_mods << 4);
        (0..8).all(|i| self.key(224 + i, (mask & !ignored) & (1 << i) != 0, steps))
    }
    pub(crate) fn stop(&mut self, steps: &mut Vec<Step>) -> bool {
        self.outcome.released |= !self.down.is_empty() || self.buttons != 0;
        while let Some(&k) = self.down.last() {
            // Capacity was reserved when we accepted the original press.
            if !self.key(k, false, steps) {
                break;
            }
        }
        if self.buttons != 0 {
            self.push(steps, Step::Buttons(0));
            self.buttons = 0;
        }
        false
    }

    fn moved(
        &mut self,
        steps: &mut Vec<Step>,
        tracking: Movement,
        area: Option<egui::Rect>,
        pos: egui::Pos2,
        scale: f32,
    ) -> bool {
        let Some(Step::Cursor(x, y)) = area.and_then(|bounds| cursor(bounds, pos)) else {
            return true;
        };
        let origin = *self.origin.get_or_insert(pos);
        if self
            .motion_ms
            .is_some_and(|at| self.now_ms.saturating_sub(at) < 16)
        {
            return true;
        }
        self.motion_ms = Some(self.now_ms);
        let step = match tracking {
            Movement::Off => return true,
            Movement::Foreground => Step::Foreground(x, y),
            Movement::StartPoint => {
                let delta = (pos - origin) * scale;
                Step::Offset(delta.x.round() as i32, delta.y.round() as i32)
            }
            _ => Step::Cursor(x, y),
        };
        self.push(steps, step)
    }

    fn wheel(&mut self, steps: &mut Vec<Step>, horizontal: bool, delta: f32, lines: bool) -> bool {
        if !delta.is_finite() || delta == 0. {
            return true;
        }
        let count = if lines {
            let remainder = &mut self.wheel_lines[usize::from(horizontal)];
            let total = *remainder + delta;
            *remainder = total.fract();
            total.trunc() as i32
        } else {
            // A pixel gesture has no device-independent detent size.
            if delta > 0. { 1 } else { -1 }
        };
        let action = if horizontal {
            Step::HorizontalWheel(count > 0)
        } else {
            Step::Wheel(count > 0)
        };
        (0..count.unsigned_abs()).all(|_| self.push(steps, action.clone()))
    }

    pub fn capture(
        &mut self,
        ctx: &egui::Context,
        steps: &mut Vec<Step>,
        tracking: Movement,
    ) -> bool {
        let (events, focus, mods, time, area) = ctx.input(|i| {
            (
                recording_events(i),
                i.focused,
                i.modifiers,
                i.time,
                tracking.area(i),
            )
        });
        let frame = (time * 1000.).round() as u64;
        let starting = self.started_ms.is_none();
        self.clock(frame);
        if !focus || events.contains(&Event::WindowFocused(false)) {
            return self.end(steps, End::Focus);
        }
        if steps.len() >= LIMIT {
            return self.end(steps, End::Capacity);
        }
        if events.len() > LIMIT {
            return self.end(steps, End::Overflow);
        }
        if tracking != Movement::Off {
            let Some(area) = area.filter(|a| a.is_finite() && a.is_positive()) else {
                return self.end(steps, End::Display);
            };
            let display = (area, ctx.pixels_per_point());
            if self
                .display
                .replace(display)
                .is_some_and(|previous| previous != display)
            {
                return self.end(steps, End::Display);
            }
        }
        let fallback = |events| {
            (
                editor_events(events)
                    .into_iter()
                    .map(|e| (e, frame))
                    .collect::<Vec<_>>(),
                modifier_bits(mods),
            )
        };
        #[cfg(windows)]
        let (mut events, mods) = match windows::recording(ctx) {
            Some(batch) if batch.overflow => return self.end(steps, End::Overflow),
            Some(batch) => batch.interleave(events, self.shortcut, frame),
            None => fallback(events),
        };
        #[cfg(not(windows))]
        let (mut events, mods) = fallback(events);
        // A missing timestamp (initial modifiers, a synthetic editor
        // event) must not move an earlier action past the next native one.
        let mut next = frame;
        for (_, at) in events.iter_mut().rev() {
            next = next.min(*at);
            *at = next;
        }
        if starting {
            self.started_ms = Some(next);
        }
        for (e, at) in events {
            self.clock(at);
            let e = match e {
                Input::Key {
                    code,
                    pressed,
                    mods,
                } => {
                    if pressed
                        && self.shortcut.is_some_and(|hotkey| {
                            code == hotkey.usage && ((mods & 15) | (mods >> 4)) == hotkey.mods
                        })
                    {
                        return self.finish_shortcut(steps, mods);
                    }
                    if code == 41 && pressed {
                        return self.end(steps, End::Escape);
                    }
                    if !self.modifiers(mods, steps) || !self.key(code, pressed, steps) {
                        return self.stop(steps);
                    }
                    continue;
                }
                Input::Modifiers(mask) => {
                    if !self.modifiers(mask, steps) {
                        return self.stop(steps);
                    }
                    continue;
                }
                #[cfg(windows)]
                Input::StopShortcut(mask) => return self.finish_shortcut(steps, mask),
                Input::Pointer(e) => e,
            };
            let accepted = match e {
                Event::PointerMoved(pos) => {
                    self.moved(steps, tracking, area, pos, ctx.pixels_per_point())
                }
                Event::PointerButton {
                    button, pressed, ..
                } => {
                    let bit = match button {
                        PointerButton::Primary => 1,
                        PointerButton::Secondary => 2,
                        PointerButton::Middle => 4,
                        PointerButton::Extra1 => 8,
                        PointerButton::Extra2 => 16,
                    };
                    let mask = if pressed {
                        self.buttons | bit
                    } else {
                        self.buttons & !bit
                    };
                    if mask == self.buttons {
                        continue;
                    }
                    if !self.push(steps, Step::Buttons(mask)) {
                        return self.stop(steps);
                    }
                    self.buttons = mask;
                    true
                }
                Event::MouseWheel { unit, delta, .. } => {
                    let lines = unit == egui::MouseWheelUnit::Line;
                    self.wheel(steps, false, delta.y, lines)
                        && self.wheel(steps, true, -delta.x, lines)
                }
                _ => true,
            };
            if !accepted || steps.len() >= LIMIT {
                return self.end(steps, End::Capacity);
            }
        }
        self.clock(frame);
        if !self.modifiers(mods, steps) {
            return self.stop(steps);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::{Sequence, Step::*};

    #[test]
    fn capture_areas_encode_only_absolute_cursor_positions() {
        use egui::{Rect, pos2, vec2};
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))),
            events: vec![Event::PointerMoved(pos2(400., 300.))],
            ..Default::default()
        };
        let info = raw.viewports.get_mut(&raw.viewport_id).unwrap();
        info.monitor_size = Some(vec2(1600., 1200.));
        info.inner_rect = Some(Rect::from_min_size(pos2(800., 0.), vec2(800., 600.)));
        crate::ui::offscreen_frame(&ctx, raw, |ui| {
            for (mode, expected) in [
                (Movement::Off, vec![]),
                (Movement::Window, vec![Cursor(32768, 32768)]),
                (Movement::Foreground, vec![Foreground(32768, 32768)]),
                (Movement::StartPoint, vec![Offset(0, 0)]),
                (Movement::Screen, vec![Cursor(49151, 16384)]),
            ] {
                let mut steps = vec![];
                assert!(Recorder::default().capture(ui.ctx(), &mut steps, mode));
                assert_eq!(steps, expected);
            }
        });
        let area = Rect::from_min_size(pos2(0., 0.), vec2(100., 80.));
        assert_eq!(cursor(area, area.min), Some(Cursor(0, 0)));
        assert_eq!(cursor(area, area.max), Some(Cursor(u16::MAX, u16::MAX)));
        assert!(cursor(area, pos2(-1., 10.)).is_none());
        assert!(cursor(Rect::ZERO, pos2(0., 0.)).is_none());
    }
    #[test]
    fn offsets_refer_to_the_first_position_even_after_throttling() {
        let mut r = Recorder::new(3);
        let mut steps = vec![];
        let area = Some(egui::Rect::from_min_max(
            egui::Pos2::ZERO,
            egui::pos2(100., 100.),
        ));
        for (ms, x) in [(0, 32.), (5, 89.), (16, 12.), (33, 42.)] {
            r.now_ms = ms;
            assert!(r.moved(
                &mut steps,
                Movement::StartPoint,
                area,
                egui::pos2(x, 20.),
                1.5
            ));
        }
        // No Delay controls the spacing between actions. A recorded
        // movement keeps the elapsed time between its sampled points.
        assert_eq!(
            steps,
            [
                Offset(0, 0),
                Delay(16),
                Offset(-30, 0),
                Delay(17),
                Offset(15, 0)
            ]
        );
    }
    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }
    fn click(pressed: bool) -> Event {
        Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }
    fn frame(
        recorder: &mut Recorder,
        steps: &mut Vec<Step>,
        events: Vec<Event>,
        time: f64,
    ) -> bool {
        let ctx = egui::Context::default();
        let mut running = true;
        crate::ui::offscreen_frame(
            &ctx,
            egui::RawInput {
                events,
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                running = recorder.capture(ui.ctx(), steps, Movement::Off);
            },
        );
        running
    }
    #[test]
    fn record_hotkey_never_becomes_a_recorded_action() {
        let chord = crate::hotkeys::Chord { usage: 59, mods: 1 };
        let mut steps = vec![Delay(44)];
        let mut rec = Recorder::new(0).with_shortcut(Some(chord), steps.len(), true);
        assert!(rec.modifiers(1, &mut steps));
        assert!(rec.modifiers(0, &mut steps));
        assert!(frame(
            &mut rec,
            &mut steps,
            vec![
                key(Key::A, true, Modifiers::NONE),
                key(Key::A, false, Modifiers::NONE)
            ],
            1.
        ));
        rec.now_ms = 1170;
        assert!(rec.modifiers(1, &mut steps));
        assert_eq!(steps.last(), Some(&Down(224)));
        assert!(!frame(
            &mut rec,
            &mut steps,
            vec![key(Key::F2, true, Modifiers::CTRL)],
            1.18
        ));
        assert_eq!(steps, [Delay(44), Down(4), Up(4)]);
        assert!(rec.down.is_empty());
        assert_eq!(rec.outcome.reason, End::Shortcut);
        assert!(rec.outcome.complete());
    }
    #[test]
    fn captures_shortcuts_in_one_frame_and_stops_at_escape() {
        let mut r = Recorder::default();
        let mut steps = vec![];
        let events = vec![
            click(false),
            key(Key::PageUp, true, Modifiers::SHIFT),
            key(Key::PageUp, false, Modifiers::SHIFT),
            key(Key::Minus, true, Modifiers::NONE),
            key(Key::Escape, true, Modifiers::NONE),
            key(Key::A, true, Modifiers::NONE),
        ];
        assert!(!frame(&mut r, &mut steps, events, 1.));
        assert_eq!(
            steps,
            vec![Down(225), Down(75), Up(75), Up(225), Down(45), Up(45)]
        );
        assert_eq!(usage(Key::Quote), Some(52));
        assert_eq!(usage(Key::PageDown), Some(78));
    }
    #[test]
    fn clipboard_shortcuts_capture_keys_without_copying_clipboard_contents() {
        let mut r = Recorder::default();
        let mut steps = vec![];
        let events = vec![
            Event::ModifiersChanged(Modifiers::CTRL),
            Event::Copy,
            key(Key::C, false, Modifiers::CTRL),
            Event::Paste("do not record this".into()),
            key(Key::V, false, Modifiers::CTRL),
            Event::ModifiersChanged(Modifiers::NONE),
            Event::Paste("unrelated".into()),
        ];
        assert!(frame(&mut r, &mut steps, events, 1.));
        assert_eq!(
            steps,
            [Down(224), Down(6), Up(6), Down(25), Up(25), Up(224)]
        );
    }
    #[test]
    fn focus_loss_releases_previous_inputs_without_recording_new_ones() {
        let mut r = Recorder::default();
        let mut steps = vec![];
        assert!(frame(
            &mut r,
            &mut steps,
            vec![click(true), click(true)],
            1.
        ));
        assert!(frame(
            &mut r,
            &mut steps,
            vec![key(Key::A, true, Modifiers::NONE)],
            1.075
        ));
        assert!(!frame(
            &mut r,
            &mut steps,
            vec![
                Event::WindowFocused(false),
                key(Key::B, true, Modifiers::NONE)
            ],
            1.187
        ));
        assert_eq!(
            steps,
            vec![
                Buttons(1),
                Delay(75),
                Down(4),
                Delay(112),
                Up(4),
                Buttons(0)
            ]
        );
        assert_eq!(r.outcome.reason, End::Focus);
        assert_eq!(r.outcome.elapsed, 187);
        assert!(r.outcome.released);
        assert!(!r.outcome.complete());
    }
    #[test]
    fn wheel_lines_preserve_fractional_and_simultaneous_directions_but_bound_extremes() {
        let mut r = Recorder::new(3);
        let mut steps = vec![];
        for (horizontal, delta) in [(false, 0.25), (true, -0.5), (false, 1.75), (true, -0.5)] {
            assert!(r.wheel(&mut steps, horizontal, delta, true));
        }
        assert_eq!(steps, [Wheel(true), Wheel(true), HorizontalWheel(false)]);
        assert!(r.wheel(&mut steps, true, 25., false));
        assert_eq!(steps.last(), Some(&HorizontalWheel(true)));
        assert!(!r.wheel(&mut steps, false, f32::MAX, true));
        assert_eq!(steps.len(), LIMIT);
        assert_eq!(r.outcome.reason, End::Capacity);
    }

    #[test]
    fn repeated_stops_preserve_held_release_and_overflow_reports() {
        let mut r = Recorder::default();
        let mut steps = Vec::new();
        assert!(frame(&mut r, &mut steps, vec![click(true)], 0.1));
        assert!(!frame(
            &mut r,
            &mut steps,
            vec![click(false); LIMIT + 1],
            0.2
        ));
        r.stop(&mut steps);
        assert_eq!(steps, [Buttons(1), Delay(100), Buttons(0)]);
        assert_eq!(r.outcome.reason, End::Overflow);
        assert!(r.outcome.released);
        assert!(!r.outcome.complete());
    }
    #[test]
    fn a_long_idle_gap_keeps_actual_duration_when_the_editor_delay_is_capped() {
        let mut r = Recorder::default();
        let mut steps = vec![];
        assert!(frame(&mut r, &mut steps, vec![click(true)], 3.));
        assert!(frame(&mut r, &mut steps, vec![click(false)], 64.25));
        assert!(!frame(
            &mut r,
            &mut steps,
            vec![key(Key::Escape, true, Modifiers::NONE)],
            65.
        ));
        assert_eq!(steps, [Buttons(1), Delay(60000), Buttons(0)]);
        assert_eq!(r.outcome.reason, End::Escape);
        assert_eq!(r.outcome.elapsed, 62000);
        assert!(r.outcome.shortened);
        assert!(!r.outcome.complete());
    }
    #[test]
    fn recording_limit_reserves_releases_for_each_timing_mode() {
        for mode in 0..=3 {
            let mut seq = Sequence {
                steps: vec![Delay(1); LIMIT - 15],
                ..Default::default()
            };
            let mut r = Recorder::new(mode);
            let mut events = vec![click(true)];
            events.extend(
                [
                    Key::A,
                    Key::B,
                    Key::C,
                    Key::D,
                    Key::E,
                    Key::F,
                    Key::G,
                    Key::H,
                ]
                .map(|k| key(k, true, Modifiers::NONE)),
            );
            assert!(!frame(&mut r, &mut seq.steps, events, 1.));
            assert!(r.down.is_empty());
            assert_eq!(r.buttons, 0);
            assert!(seq.steps.len() <= LIMIT);
            assert_eq!(r.outcome.reason, End::Capacity);
            assert!(!r.outcome.complete());
            seq.encode().unwrap();
        }
    }
}
