//! Physical key information missing from egui (e.g. Pad 3 versus 3).
//! Only accept messages delivered to our focused window while a specific
//! capture field or the macro recorder is armed. Never consume the message.
use eframe::egui::{Context, Event, Id, PointerButton};
use std::collections::VecDeque;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stroke {
    pub key: u8,
    pub pressed: bool,
    pub mods: u8,
    posted: u32,
}

/// Pointer actions always come from the editor. Retain only a matching
/// timestamp for them, never native coordinates or an extra action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pointer {
    Move,
    Button(PointerButton, bool),
    Wheel(bool),
}

impl Pointer {
    fn message(msg: u32, w: usize) -> Option<Self> {
        use PointerButton::*;
        Some(match msg {
            WM_MOUSEMOVE => Self::Move,
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Self::Wheel(msg == WM_MOUSEHWHEEL),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => {
                Self::Button(Primary, msg != WM_LBUTTONUP)
            }
            WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_RBUTTONUP => {
                Self::Button(Secondary, msg != WM_RBUTTONUP)
            }
            WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_MBUTTONUP => {
                Self::Button(Middle, msg != WM_MBUTTONUP)
            }
            WM_XBUTTONDOWN | WM_XBUTTONDBLCLK | WM_XBUTTONUP => Self::Button(
                match (w >> 16) as u16 {
                    XBUTTON1 => Extra1,
                    XBUTTON2 => Extra2,
                    _ => return None,
                },
                msg != WM_XBUTTONUP,
            ),
            _ => return None,
        })
    }
    fn event(event: &Event) -> Option<Self> {
        Some(match event {
            Event::PointerMoved(_) => Self::Move,
            Event::MouseWheel { delta, .. } => Self::Wheel(delta.y == 0.),
            Event::PointerButton {
                button, pressed, ..
            } => Self::Button(*button, *pressed),
            _ => return None,
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct Batch {
    pub keys: Vec<Stroke>,
    pointers: VecDeque<(Pointer, u32)>,
    ticks: u32,
    initial: u8,
    pub mods: u8,
    pub overflow: bool,
}

#[derive(Default)]
pub(crate) struct Input {
    owner: Option<Id>,
    batch: Batch,
}

fn requested() -> Id {
    Id::new("physical key capture")
}

fn recording_id() -> Id {
    Id::new("macro recorder physical keys")
}

fn initial_modifiers() -> u8 {
    if cfg!(test) {
        return 0;
    }
    // GetKeyState reports the modifier state of this UI thread's queue.
    // Sample only these eight keys, only when starting a focused capture.
    [
        VK_LCONTROL,
        VK_LSHIFT,
        VK_LMENU,
        VK_LWIN,
        VK_RCONTROL,
        VK_RSHIFT,
        VK_RMENU,
        VK_RWIN,
    ]
    .into_iter()
    .enumerate()
    .fold(0, |mods, (bit, key)| {
        // SAFETY: documented modifier virtual key, no pointers.
        mods | (u8::from(unsafe { GetKeyState(i32::from(key)) } < 0) << bit)
    })
}

impl Input {
    pub(crate) fn armed(&self) -> bool {
        self.owner.is_some() && !self.batch.overflow
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn message(&mut self, msg: u32, vk: usize, flags: isize) -> bool {
        if !self.armed() {
            return false;
        }
        // SAFETY: only our focused window and current message queue.
        let posted = if cfg!(test) {
            0
        } else {
            unsafe { GetMessageTime() as u32 }
        };
        self.message_at(msg, vk, flags, posted)
    }

    fn message_at(&mut self, msg: u32, vk: usize, flags: isize, posted: u32) -> bool {
        if let Some(kind) = Pointer::message(msg, vk) {
            if self.owner != Some(recording_id()) {
                return false;
            }
            if self.batch.keys.len() + self.batch.pointers.len() >= super::LIMIT {
                self.batch.overflow = true;
            } else {
                self.batch.pointers.push_back((kind, posted));
            }
            return true;
        }
        // WM_KEYDOWN / WM_SYSKEYDOWN carry the physical scan in bits 16..23,
        // E0 in bit 24 and the previous down state in bit 30.
        let pressed = match msg {
            WM_KEYDOWN | WM_SYSKEYDOWN => true,
            WM_KEYUP | WM_SYSKEYUP => false,
            _ => return false,
        };
        if pressed && flags & (1 << 30) != 0 {
            return false;
        }
        let key = match vk as u16 {
            VK_PAUSE => 72,
            VK_NUMLOCK => 83,
            VK_SNAPSHOT => 70,
            k @ VK_F13..=VK_F24 => 104 + (k - VK_F13) as u8,
            _ => {
                let scan = (flags >> 16) & 0xff;
                let Ok(k) = crate::bindings::keycodes::scan(scan as i64, flags & (1 << 24) != 0)
                else {
                    return false;
                };
                k
            }
        };
        if self.batch.keys.len() + self.batch.pointers.len() >= super::LIMIT {
            self.batch.overflow = true;
            return true;
        }
        if (224..=231).contains(&key) {
            let bit = 1 << (key - 224);
            if pressed {
                self.batch.mods |= bit;
            } else {
                self.batch.mods &= !bit;
            }
        }
        self.batch.keys.push(Stroke {
            key,
            pressed,
            mods: self.batch.mods,
            posted,
        });
        true
    }

    // Retain the modifier bits across frames, never the previous key events.
    pub(crate) fn begin(&mut self, ctx: &Context) {
        if let Some(id) = self.owner {
            if !cfg!(test) {
                // SAFETY: GetTickCount reads milliseconds since boot, on
                // the same wrapping clock as the original message time.
                self.batch.ticks = unsafe { GetTickCount() };
            }
            let batch = std::mem::take(&mut self.batch);
            self.batch = Batch::with_modifiers(batch.mods);
            ctx.data_mut(|d| d.insert_temp(id, batch));
        }
    }

    pub(crate) fn finish(&mut self, ctx: &Context, recording: bool) {
        let next = ctx.data_mut(|d| {
            if let Some(id) = self.owner {
                d.remove::<Batch>(id);
            }
            let id = d.get_temp::<Id>(requested());
            d.remove::<Id>(requested());
            id
        });
        let next = if recording {
            Some(recording_id())
        } else {
            next
        };
        let next = next.filter(|_| ctx.input(|i| i.focused));
        if next != self.owner {
            self.reset();
            self.owner = next;
            if next.is_some() {
                self.batch = Batch::with_modifiers(initial_modifiers());
            }
        }
    }
}

pub(crate) fn listen(ctx: &Context, id: Id) {
    ctx.data_mut(|d| d.insert_temp(requested(), id));
}

pub(crate) fn chord(ctx: &Context, id: Id) -> Option<Option<(u8, u8)>> {
    ctx.data_mut(|d| d.remove_temp::<Batch>(id)).map(|b| {
        if b.overflow {
            return None;
        }
        b.keys
            .into_iter()
            .find(|k| k.pressed && k.key < 224)
            .map(|k| (k.key, k.mods))
    })
}

pub(super) fn recording(ctx: &Context) -> Option<Batch> {
    ctx.data_mut(|d| d.remove_temp::<Batch>(recording_id()))
}

impl Batch {
    fn with_modifiers(mods: u8) -> Self {
        Self {
            initial: mods,
            mods,
            ..Self::default()
        }
    }

    /// Keep pointer and wheel actions in egui order. Key events are anchors
    /// only. Egui can fold Pad 3 into 3 or omit an Alt+numpad key entirely.
    /// Emit each physical transition just once, including any dropped tail.
    pub(super) fn interleave(
        mut self,
        events: Vec<eframe::egui::Event>,
        shortcut: Option<crate::hotkeys::Chord>,
        frame: u64,
    ) -> (Vec<(super::Input, u64)>, u8) {
        use super::Input as Item;
        let arrival = |posted: u32| frame.saturating_sub(super::age_ms(self.ticks, posted));
        let mut pointer = |e: Event| {
            let ms = Pointer::event(&e)
                .and_then(|kind| self.pointers.iter().position(|(k, _)| *k == kind))
                .and_then(|i| self.pointers.drain(..=i).next_back())
                .map_or(frame, |(_, posted)| arrival(posted));
            (Item::Pointer(e), ms)
        };
        let mut keys = self.keys.iter().copied();
        let mut out = Vec::with_capacity(events.len() + 1);
        // A modifier can already be down when recording starts. Its first
        // use may be a click or wheel tick, before any new key message.
        let mut mods = self.initial;
        out.push((Item::Modifiers(mods), frame));
        for event in events {
            match event {
                Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat: false,
                    ..
                } => {
                    let alias = super::usage(physical_key.unwrap_or(key));
                    // An editor-only key (for example from an IME) must
                    // not consume later physical keys across a click.
                    let Some(at) = keys.clone().position(|k| {
                        k.key < 224
                            && k.pressed == pressed
                            && alias.is_none_or(|code| {
                                k.editor_key() == code
                                // Decimal comma on keyboards without a physical egui alias.
                                || (physical_key.is_none() && k.key == 99 && code == 54)
                            })
                    }) else {
                        continue;
                    };
                    for (index, k) in keys.by_ref().take(at + 1).enumerate() {
                        mods = k.mods;
                        // The editor chooses and starts a shortcut from
                        // egui's physical key. Accept that same alias to
                        // stop (e.g. Pad Enter as Enter). For every recorded
                        // action keep the original native usage and side.
                        if index == at
                            && pressed
                            && shortcut.is_some_and(|chord| {
                                chord.mods == ((mods & 15) | (mods >> 4))
                                    && alias == Some(chord.usage)
                            })
                        {
                            out.push((Item::StopShortcut(mods), arrival(k.posted)));
                            return (out, self.mods);
                        }
                        out.push((k.input(), arrival(k.posted)));
                    }
                }
                Event::ModifiersChanged(modifiers)
                | Event::MouseWheel { modifiers, .. }
                | Event::PointerButton { modifiers, .. } => {
                    // Windows can hide the entire Alt+numpad sequence from
                    // egui. An observed modifier change still anchors all
                    // preceding strokes, even across those missing events.
                    // Never guess a side from egui's combined flags, or seek
                    // a future matching transition for an unchanged mask.
                    let visible = |m: u8| (m | (m >> 4)) & 7;
                    let want = super::modifier_bits(modifiers) & 7;
                    let changed = matches!(event, Event::ModifiersChanged(_));
                    let next = if visible(mods) != want {
                        keys.clone()
                            .position(|k| k.key >= 224 && visible(k.mods) == want)
                    } else if changed
                        && keys
                            .clone()
                            .next()
                            .is_some_and(|k| k.key >= 224 && visible(k.mods) == want)
                    {
                        // An additional side or Windows key can leave the
                        // combined Ctrl, Shift and Alt state unchanged.
                        Some(0)
                    } else {
                        None
                    };
                    if let Some(n) = next {
                        for k in keys.by_ref().take(n + 1) {
                            mods = k.mods;
                            out.push((k.input(), arrival(k.posted)));
                        }
                    }
                    if !changed {
                        out.push(pointer(event));
                    }
                }
                Event::PointerMoved(_) => out.push(pointer(event)),
                _ => {}
            }
        }
        out.extend(keys.map(|k| (k.input(), arrival(k.posted))));
        (out, self.mods)
    }
}

impl Stroke {
    // egui-winit folds these physical keypad keys into ordinary keys.
    // A hidden Alt+numpad stroke cannot stand in for an unrelated stop key.
    fn editor_key(self) -> u8 {
        match self.key {
            84 => 56,                 // Divide
            86 => 45,                 // Subtract
            88 => 40,                 // Enter
            89..=97 => self.key - 59, // Pad 1–9
            98 => 39,                 // Pad 0
            99 => 55,                 // Decimal
            other => other,
        }
    }

    fn input(self) -> super::Input {
        if self.key >= 224 {
            super::Input::Modifiers(self.mods)
        } else {
            super::Input::Key {
                code: self.key,
                pressed: self.pressed,
                mods: self.mods,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bindings::Step::*,
        recorder::{Movement, Recorder},
    };
    use eframe::egui::{Event, Key, Modifiers, RawInput};

    fn flag(scan: u8, extended: bool) -> isize {
        (isize::from(scan) << 16) | ((extended as isize) << 24)
    }

    fn apply(
        input: &mut Input,
        ctx: &Context,
        rec: &mut Recorder,
        steps: &mut Vec<crate::bindings::Step>,
        events: Vec<Event>,
    ) -> bool {
        let mut running = true;
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                input.begin(ui.ctx());
                running = rec.capture(ui.ctx(), steps, Movement::Off);
                input.finish(ui.ctx(), running);
            },
        );
        running
    }

    fn click(pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton {
            pos: eframe::egui::Pos2::ZERO,
            button: eframe::egui::PointerButton::Primary,
            pressed,
            modifiers,
        }
    }

    fn wheel(modifiers: Modifiers) -> Event {
        Event::MouseWheel {
            unit: eframe::egui::MouseWheelUnit::Line,
            delta: eframe::egui::vec2(-1., 1.),
            phase: eframe::egui::TouchPhase::Move,
            modifiers,
        }
    }

    #[test]
    fn queued_taps_clicks_and_scroll_use_message_times_even_across_clock_wrap() {
        let mut input = Input {
            owner: Some(recording_id()),
            ..Default::default()
        };
        let mut rec = Recorder::new(0);
        let mut steps = Vec::new();
        input.batch.ticks = 30;
        for (msg, flags, posted) in [
            (WM_KEYDOWN, flag(30, false), u32::MAX - 29),
            (WM_KEYUP, flag(30, false), u32::MAX - 22),
            (WM_LBUTTONDOWN, 0, u32::MAX - 11),
            (WM_LBUTTONUP, 0, 8),
            (WM_MOUSEWHEEL, 0, 25),
        ] {
            assert!(input.message_at(msg, 0, flags, posted));
        }
        let key = |pressed| Event::Key {
            key: Key::A,
            physical_key: Some(Key::A),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let ctx = Context::default();
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events: vec![
                    key(true),
                    key(false),
                    click(true, Modifiers::NONE),
                    click(false, Modifiers::NONE),
                    Event::MouseWheel {
                        unit: eframe::egui::MouseWheelUnit::Line,
                        delta: eframe::egui::vec2(0., 2.),
                        phase: eframe::egui::TouchPhase::Move,
                        modifiers: Modifiers::NONE,
                    },
                ],
                time: Some(2.),
                ..Default::default()
            },
            |ui| {
                input.begin(ui.ctx());
                assert!(rec.capture(ui.ctx(), &mut steps, Movement::Off));
            },
        );
        assert_eq!(
            steps,
            [
                Down(4),
                Delay(7),
                Up(4),
                Delay(11),
                Buttons(1),
                Delay(20),
                Buttons(0),
                Delay(17),
                Wheel(true),
                Wheel(true)
            ]
        );
        assert_eq!(rec.outcome.elapsed, 60);
    }

    #[test]
    fn pointer_timing_metadata_never_generates_actions_or_reaches_a_shortcut_field() {
        let mut input = Input {
            owner: Some(Id::new("field")),
            ..Default::default()
        };
        assert!(!input.message(WM_MOUSEWHEEL, 0, 0));
        assert!(input.batch.pointers.is_empty());
        input.owner = Some(recording_id());
        assert!(input.message(WM_RBUTTONDOWN, 0, 0));
        let ctx = Context::default();
        let mut rec = Recorder::default();
        let mut steps = vec![];
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        assert!(steps.is_empty());
        input.batch.overflow = true;
        assert!(!apply(
            &mut input,
            &ctx,
            &mut rec,
            &mut steps,
            vec![click(true, Modifiers::NONE)]
        ));
        assert_eq!(rec.outcome.reason, crate::recorder::End::Overflow);
        assert!(steps.is_empty());
    }

    #[test]
    fn already_held_modifiers_precede_the_first_click_and_scroll() {
        let ctx = Context::default();
        let mut input = Input::default();
        let mut rec = Recorder::new(3);
        let mut steps = Vec::new();
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        // Simulate the focused window's initial right Ctrl + right Shift.
        input.batch = Batch::with_modifiers(0x30);
        let mods = Modifiers::CTRL | Modifiers::SHIFT;
        assert!(apply(
            &mut input,
            &ctx,
            &mut rec,
            &mut steps,
            vec![click(true, mods), wheel(mods), click(false, mods)],
        ));
        assert_eq!(
            steps,
            [
                Down(228),
                Down(229),
                Buttons(1),
                Wheel(true),
                HorizontalWheel(true),
                Buttons(0)
            ]
        );
        assert!(input.message(WM_KEYUP, 0, flag(0x36, false)));
        assert!(input.message(WM_KEYUP, 0, flag(0x1d, true)));
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        assert_eq!(&steps[6..], [Up(229), Up(228)]);
    }

    #[test]
    fn held_sides_survive_mouse_and_keyboard_actions_without_the_start_shortcut() {
        use crate::hotkeys::Chord;
        for side in [0, 4] {
            let ctx = Context::default();
            let mut input = Input::default();
            let hotkey = Chord { usage: 58, mods: 1 };
            let mut rec = Recorder::new(3).with_shortcut(Some(hotkey), 0, true);
            let mut steps = Vec::new();
            // The shortcut's Ctrl is ignored until released. Keep the
            // other physical keys, including Win (absent from egui).
            input.owner = Some(recording_id());
            input.batch = Batch::with_modifiers(0x0f << side);
            let mods = Modifiers::CTRL | Modifiers::SHIFT | Modifiers::ALT;
            let key = |pressed| Event::Key {
                key: Key::A,
                physical_key: Some(Key::A),
                pressed,
                repeat: false,
                modifiers: mods,
            };
            assert!(input.message(WM_SYSKEYDOWN, 0, flag(0x1e, false)));
            assert!(input.message(WM_SYSKEYUP, 0, flag(0x1e, false)));
            assert!(apply(
                &mut input,
                &ctx,
                &mut rec,
                &mut steps,
                vec![
                    wheel(mods),
                    key(true),
                    click(true, mods),
                    key(false),
                    click(false, mods)
                ],
            ));
            rec.stop(&mut steps);
            assert_eq!(
                steps,
                [
                    Down(225 + side),
                    Down(226 + side),
                    Down(227 + side),
                    Wheel(true),
                    HorizontalWheel(true),
                    Down(4),
                    Buttons(1),
                    Up(4),
                    Buttons(0),
                    Up(227 + side),
                    Up(226 + side),
                    Up(225 + side),
                ]
            );
        }
    }

    #[test]
    fn pointer_snapshots_anchor_short_physical_modifiers_between_frames() {
        let ctx = Context::default();
        let mut input = Input::default();
        let mut rec = Recorder::new(3);
        let mut steps = Vec::new();
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        for (msg, scan, ext) in [
            (WM_KEYDOWN, 0x1d, true),
            (WM_KEYUP, 0x1d, true),
            (WM_KEYDOWN, 0x36, false),
            (WM_KEYUP, 0x36, false),
        ] {
            assert!(input.message(msg, 0, flag(scan, ext)));
        }
        assert!(apply(
            &mut input,
            &ctx,
            &mut rec,
            &mut steps,
            vec![
                wheel(Modifiers::CTRL),
                click(true, Modifiers::SHIFT),
                click(false, Modifiers::NONE),
            ],
        ));
        assert_eq!(
            steps,
            [
                Down(228),
                Wheel(true),
                HorizontalWheel(true),
                Up(228),
                Down(229),
                Buttons(1),
                Up(229),
                Buttons(0)
            ]
        );
    }

    #[test]
    fn hidden_alt_numpad_strokes_finish_before_a_plain_click_in_the_same_frame() {
        for right in [false, true] {
            for explicit in [false, true] {
                let ctx = Context::default();
                let mut input = Input::default();
                let mut rec = Recorder::new(3);
                let mut steps = Vec::new();
                assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
                let alt = flag(0x38, right);
                let pad = flag(0x51, false);
                for (msg, flags) in [
                    (WM_SYSKEYDOWN, alt),
                    (WM_SYSKEYDOWN, pad),
                    (WM_SYSKEYUP, pad),
                    (WM_SYSKEYUP, alt),
                ] {
                    assert!(input.message(msg, 0, flags));
                }
                let mut events = vec![Event::ModifiersChanged(Modifiers::ALT)];
                if explicit {
                    events.push(Event::ModifiersChanged(Modifiers::NONE));
                }
                events.extend([click(true, Modifiers::NONE), click(false, Modifiers::NONE)]);
                assert!(apply(&mut input, &ctx, &mut rec, &mut steps, events));
                let alt = if right { 230 } else { 226 };
                assert_eq!(
                    steps,
                    [Down(alt), Down(91), Up(91), Up(alt), Buttons(1), Buttons(0)]
                );
            }
        }
    }

    #[test]
    fn unmatched_editor_event_does_not_move_a_later_stroke_before_a_click() {
        let ctx = Context::default();
        let mut input = Input::default();
        let mut rec = Recorder::new(3);
        let mut steps = Vec::new();
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        // An IME-generated key event may not have a recorded physical scan.
        assert!(!input.message(WM_KEYDOWN, 0, flag(0, false)));
        assert!(input.message(WM_KEYDOWN, 0, flag(0x1e, false)));
        assert!(input.message(WM_KEYUP, 0, flag(0x1e, false)));
        let event = |key, pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert!(apply(
            &mut input,
            &ctx,
            &mut rec,
            &mut steps,
            vec![
                event(Key::Enter, true),
                click(true, Modifiers::NONE),
                click(false, Modifiers::NONE),
                event(Key::A, true),
                event(Key::A, false),
            ],
        ));
        assert_eq!(steps, [Buttons(1), Buttons(0), Down(4), Up(4)]);
    }

    #[test]
    fn hidden_pad_strokes_precede_the_actual_stop_shortcut() {
        for (key, code, scan, extended) in [(Key::A, 4, 0x1e, false), (Key::Enter, 40, 0x1c, true)]
        {
            let ctx = Context::default();
            let mut input = Input::default();
            let mut rec = Recorder::new(3).with_shortcut(
                Some(crate::hotkeys::Chord {
                    usage: code,
                    mods: 4,
                }),
                0,
                false,
            );
            let mut steps = Vec::new();
            assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
            for (message, flags) in [
                (WM_SYSKEYDOWN, flag(0x38, false)),
                (WM_SYSKEYDOWN, flag(0x51, false)),
                (WM_SYSKEYUP, flag(0x51, false)),
                (WM_SYSKEYDOWN, flag(scan, extended)),
            ] {
                assert!(input.message(message, 0, flags));
            }
            assert!(!apply(
                &mut input,
                &ctx,
                &mut rec,
                &mut steps,
                vec![
                    Event::ModifiersChanged(Modifiers::ALT),
                    Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::ALT
                    }
                ]
            ));
            assert_eq!(steps, [Down(226), Down(91), Up(91), Up(226)]);
        }
    }

    #[test]
    fn recording_shortcut_accepts_the_same_keypad_alias_to_start_and_stop() {
        use crate::hotkeys::Chord;
        for (alias, scan, keypad) in [
            (Key::Num3, flag(0x51, false), 91),
            (Key::Enter, flag(0x1c, true), 88),
        ] {
            let ctx = Context::default();
            let mut input = Input::default();
            let chord = Chord {
                usage: crate::recorder::usage(alias).unwrap(),
                mods: 1,
            };
            let mut rec = Recorder::new(3).with_shortcut(Some(chord), 0, true);
            let mut steps = Vec::new();
            assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
            let key = |pressed, modifiers| Event::Key {
                key: alias,
                physical_key: Some(alias),
                pressed,
                repeat: false,
                modifiers,
            };
            // Without Ctrl the pad key keeps its own identity. With
            // right Ctrl it stops the take without leaving Ctrl held.
            assert!(input.message(WM_KEYDOWN, 0, scan));
            assert!(input.message(WM_KEYUP, 0, scan));
            assert!(input.message(WM_KEYDOWN, 0, flag(0x1d, true)));
            assert!(input.message(WM_KEYDOWN, 0, scan));
            assert!(!apply(
                &mut input,
                &ctx,
                &mut rec,
                &mut steps,
                vec![
                    key(true, Modifiers::NONE),
                    key(false, Modifiers::NONE),
                    Event::ModifiersChanged(Modifiers::CTRL),
                    key(true, Modifiers::CTRL)
                ]
            ));
            assert_eq!(steps, [Down(keypad), Up(keypad)]);
            assert!(!input.armed());
        }
    }

    #[test]
    fn focused_recorder_keeps_alt_sides_and_the_numpad_across_frames() {
        for right in [false, true] {
            let ctx = Context::default();
            let mut input = Input::default();
            let mut rec = Recorder::new(3);
            let mut steps = Vec::new();
            assert!(!input.message(WM_KEYDOWN, 0, flag(0x51, false)));
            assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
            let alt = flag(0x38, right);
            let pad = flag(0x51, false);
            assert!(input.message(WM_SYSKEYDOWN, 0, alt));
            assert!(input.message(WM_SYSKEYDOWN, 0, pad));
            assert!(!input.message(WM_SYSKEYDOWN, 0, pad | (1 << 30)));
            let egui_num = Event::Key {
                key: Key::Num3,
                physical_key: Some(Key::Num3),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::ALT,
            };
            assert!(apply(
                &mut input,
                &ctx,
                &mut rec,
                &mut steps,
                vec![egui_num]
            ));
            let modifier = if right { 230 } else { 226 };
            assert_eq!(steps, [Down(modifier), Down(91)]);
            assert!(input.message(WM_SYSKEYUP, 0, pad));
            assert!(input.message(WM_SYSKEYUP, 0, alt));
            // Windows can withhold the egui events for Alt+numeric input.
            assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
            assert_eq!(steps, [Down(modifier), Down(91), Up(91), Up(modifier)]);
            assert!(input.message(WM_KEYDOWN, 0, flag(0x01, false)));
            assert!(!apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
            assert!(!input.message(WM_KEYDOWN, 0, pad));
        }
    }
    #[test]
    fn capture_never_crosses_fields_or_focus_and_releases_on_loss() {
        let ctx = Context::default();
        let mut input = Input::default();
        let mut rec = Recorder::new(3);
        let mut steps = Vec::new();
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        assert!(input.message(WM_KEYDOWN, 0, flag(0x1d, true)));
        assert!(input.message(WM_KEYDOWN, 0, flag(0x4d, true)));
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        assert_eq!(steps, [Down(228), Down(79)]);
        input.reset();
        assert!(!input.message(WM_KEYDOWN, 0, flag(4, false)));
        assert!(!apply(
            &mut input,
            &ctx,
            &mut rec,
            &mut steps,
            vec![Event::WindowFocused(false)]
        ));
        assert_eq!(steps, [Down(228), Down(79), Up(79), Up(228)]);
    }

    #[test]
    fn short_chord_between_frames_does_not_need_egui_modifier_events() {
        let ctx = Context::default();
        let mut input = Input::default();
        let mut rec = Recorder::new(3);
        let mut steps = Vec::new();
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        for code in [0x1d, 0x38, 0x21] {
            assert!(input.message(WM_SYSKEYDOWN, 0, flag(code, false)));
        }
        for code in [0x21, 0x38, 0x1d] {
            assert!(input.message(WM_SYSKEYUP, 0, flag(code, false)));
        }
        assert!(apply(&mut input, &ctx, &mut rec, &mut steps, vec![]));
        assert_eq!(
            steps,
            [Down(224), Down(226), Down(9), Up(9), Up(226), Up(224)]
        );
    }

    #[test]
    fn only_an_armed_owner_can_consume_keys_and_overflow_discards_the_chord() {
        let ctx = Context::default();
        let mut input = Input::default();
        let a = Id::new("first");
        let b = Id::new("second");
        // An unfocused window must discard the request.
        listen(&ctx, a);
        input.finish(&ctx, false);
        assert!(!input.armed());
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| listen(ui.ctx(), a));
        input.finish(&ctx, false);
        assert!(input.armed());
        assert!(!input.message(WM_CHAR, 0, flag(0x51, false)));
        assert!(!input.message(WM_KEYDOWN, 0, 0));
        assert!(input.message(WM_KEYDOWN, VK_PAUSE.into(), flag(0x45, false)));
        input.begin(&ctx);
        assert_eq!(chord(&ctx, b), None);
        assert_eq!(chord(&ctx, a), Some(Some((72, 0))));
        assert_eq!(chord(&ctx, a), None);
        listen(&ctx, b);
        input.finish(&ctx, false);
        for _ in 0..=super::super::LIMIT {
            assert!(input.message(WM_SYSKEYDOWN, 0, flag(0x21, false)));
        }
        assert!(!input.armed());
        input.begin(&ctx);
        assert_eq!(chord(&ctx, b), Some(None));
        input.finish(&ctx, false);
        assert!(!input.armed());
    }
}
