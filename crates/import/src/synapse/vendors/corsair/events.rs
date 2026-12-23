//! Translate one action at a time. Keyboard and mouse state never carries
//! across actions, even when the same event is referenced by two macros.
use super::{Canvas, Node, OnceCell, Sequence, Step, child, number, text};
use crate::{
    bindings::{MEDIA, MacroPart, key_id, keycodes},
    synapse::{mouse, multimedia},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;

const MAX_ROWS: usize = 100_000;

pub(super) struct Timeline<'a> {
    pub steps: Vec<Step>,
    pub notes: Vec<&'static str>,
    keys: BTreeSet<u8>,
    buttons: u8,
    media: multimedia::Press,
    canvas: &'a OnceCell<Canvas>,
    point: [i32; 2],
    absolute: bool,
}

impl<'a> Timeline<'a> {
    pub fn new(canvas: &'a OnceCell<Canvas>) -> Self {
        Self {
            steps: vec![],
            notes: vec![],
            keys: BTreeSet::new(),
            buttons: 0,
            media: multimedia::Press::default(),
            canvas,
            point: [0, 0],
            absolute: false,
        }
    }

    pub fn finish(&mut self, name: &str) -> Result<Sequence> {
        ensure!(!self.steps.is_empty(), "empty macro");
        ensure!(
            self.keys.is_empty() && self.buttons == 0,
            "unreleased key or mouse button"
        );
        self.media.idle()?;
        let seq = Sequence {
            name: name.to_owned(),
            steps: std::mem::take(&mut self.steps),
        };
        seq.validate_structure()?;
        Ok(seq)
    }

    fn push(&mut self, row: Step) -> Result<()> {
        ensure!(self.steps.len() < MAX_ROWS, "too many rows");
        self.steps.push(row);
        Ok(())
    }

    pub fn event(&mut self, kind: &str, data: Node<'_, '_>) -> Result<()> {
        // The same object can be referenced many times. Bound its cost
        // independently of the document limit before inspecting its fields.
        ensure!(data.range().len() <= 16_384, "oversized event");
        match kind {
            "KeyboardMacroActionEvent" => {
                let keys = child(data, "keys").context("missing keys")?;
                let names = keys
                    .children()
                    .filter(Node::is_element)
                    .map(|k| k.text().unwrap_or_default().trim())
                    .take(33)
                    .collect::<Vec<_>>();
                self.chord(&names, text(data, "sub").context("missing key direction")?)
            }
            // iCUE converts a media action to one event containing its
            // numeric HID consumer usage. Unlike a KeyPress it is a tap.
            "ConsumerDeviceMacroActionEvent" => {
                let usage = number::<u16>(data, "cdu")?;
                ensure!(
                    MEDIA.iter().any(|&(code, _)| code == usage),
                    "unsupported consumer usage {usage}"
                );
                self.media.idle()?;
                self.push(Step::Media(usage))?;
                self.push(Step::Media(0))
            }
            "DelayMacroActionEvent" => match text(data, "useRandom") {
                Some("true" | "1") => self.push(Step::RandomDelay(
                    number(data, "delayMin")?,
                    number(data, "delayMax")?,
                )),
                Some("false" | "0") | None => self.push(Step::Delay(number(data, "delay")?)),
                _ => bail!("invalid delay mode"),
            },
            "MouseButtonMacroActionEvent" => self.click(
                number(data, "button")?,
                text(data, "sub").context("missing mouse direction")?,
            ),
            "MouseScrollMacroActionEvent" => self.scroll(number(data, "x")?, number(data, "y")?),
            "MouseMoveMacroActionEvent" => {
                let absolute = match text(data, "isAbsolute") {
                    Some("true" | "1") => true,
                    Some("false" | "0") => false,
                    _ => bail!("invalid cursor mode"),
                };
                self.position(absolute, [number(data, "x")?, number(data, "y")?])
            }
            _ => bail!("unsupported event type {kind}"),
        }
    }

    fn chord(&mut self, names: &[&str], direction: &str) -> Result<()> {
        ensure!((1..=32).contains(&names.len()), "invalid keyboard chord");
        match direction {
            "KeyPress" | "Press" => names.iter().try_for_each(|key| self.edge(key, true)),
            "KeyRelease" | "Release" => names.iter().try_for_each(|key| self.edge(key, false)),
            "KeyStroke" | "Stroke" => {
                for key in names {
                    self.edge(key, true)?;
                }
                names.iter().rev().try_for_each(|key| self.edge(key, false))
            }
            _ => bail!("unknown keyboard action"),
        }
    }

    fn edge(&mut self, name: &str, down: bool) -> Result<()> {
        ensure!(!name.is_empty() && name.len() <= 64, "invalid key name");
        let consumer = match name {
            "PlayPause" => Some(0xcd),
            "ScanNextTrack" | "NextTrack" => Some(0xb5),
            "ScanPreviousTrack" | "PrevTrack" => Some(0xb6),
            "Stop" => Some(0xb7),
            "Mute" => Some(0xe2),
            "VolumeUp" => Some(0xe9),
            "VolumeDown" => Some(0xea),
            _ => None,
        };
        let row = if let Some(code) = consumer {
            self.media.event(code, down)?
        } else {
            let key = usage(name).with_context(|| format!("unsupported key {name}"))?;
            if down {
                ensure!(self.keys.insert(key), "duplicate key press");
                Step::Down(key)
            } else {
                ensure!(self.keys.remove(&key), "unmatched key release");
                Step::Up(key)
            }
        };
        self.push(row)
    }

    fn click(&mut self, bit: u8, sub: &str) -> Result<()> {
        ensure!(
            bit.is_power_of_two() && bit <= 16,
            "unsupported mouse button"
        );
        let key = bit.trailing_zeros() as u8;
        let clicks = match sub {
            "ButtonPress" | "ButtonRelease" => {
                let step = mouse(&mut self.buttons, key, sub == "ButtonPress")?;
                return self.push(step);
            }
            "ButtonClick" => 1,
            "ButtonDoubleClick" if bit == 1 && self.buttons & 1 == 0 => {
                self.push(Step::DoubleClick(true))?;
                return self.push(Step::DoubleClick(false));
            }
            "ButtonDoubleClick" => 2,
            "ButtonTrippleClick" => 3, // Spelling in CUE's serialized enum.
            _ => bail!("unsupported mouse action"),
        };
        for _ in 0..clicks {
            for down in [true, false] {
                let step = mouse(&mut self.buttons, key, down)?;
                self.push(step)?;
            }
        }
        Ok(())
    }

    fn scroll(&mut self, x: i32, y: i32) -> Result<()> {
        for (ticks, step) in [(x, Step::HorizontalWheel(x > 0)), (y, Step::Wheel(y > 0))] {
            let count = ticks.unsigned_abs() as usize;
            ensure!(count <= MAX_ROWS - self.steps.len(), "too many wheel ticks");
            self.steps.extend(std::iter::repeat_n(step, count));
        }
        Ok(())
    }

    fn position(&mut self, absolute: bool, xy: [i32; 2]) -> Result<()> {
        // CUE offsets are from the preceding cursor position. UnSynapsed
        // offsets are from the point where playback started.
        if absolute {
            self.absolute = true;
            self.point = xy;
        } else {
            for (coordinate, delta) in self.point.iter_mut().zip(xy) {
                *coordinate = coordinate
                    .checked_add(delta)
                    .context("cursor position overflow")?;
            }
        }
        let [x, y] = self.point.map(f64::from);
        let canvas = self.canvas.get_or_init(Canvas::local);
        self.push(canvas.decode(if self.absolute { 1 } else { 3 }, x, y)?)
    }

    pub fn repeat(&mut self, base: Node<'_, '_>) -> Result<()> {
        let hints = child(base, "executionHints");
        let trigger = hints.and_then(|n| text(n, "execHint")).unwrap_or("OnPress");
        if hints.and_then(|n| text(n, "retainOriginalKeyOutput")) == Some("true") {
            self.notes
                .push("The original key output is an iCUE assignment setting and was not copied.");
        }
        let repeat = child(base, "repeatOptions");
        if let Some(options) = repeat {
            self.repeat_options(options, trigger == "Toggle")?;
        }
        let continuous = repeat.and_then(|n| text(n, "repeatMode")) == Some("RepeatConstantly");
        self.trigger(trigger, continuous)
    }

    fn trigger(&mut self, trigger: &str, continuous: bool) -> Result<()> {
        match trigger {
            "OnPress" | "press" | "Toggle" | "WhilePressed" => (),
            "OnRelease" | "release" | "OnBoth" | "both"
                if !continuous && !self.steps.is_empty() =>
            {
                let release = if matches!(trigger, "OnRelease" | "release") {
                    std::mem::take(&mut self.steps)
                } else {
                    self.steps.clone()
                };
                self.phased(release)?;
            }
            _ => self.notes.push(
                "The original trigger stays in iCUE. Choose playback when assigning the macro.",
            ),
        }
        Ok(())
    }

    fn repeat_options(&mut self, repeat: Node<'_, '_>, toggle: bool) -> Result<()> {
        let count = match text(repeat, "repeatMode") {
            Some("NoRepeat") => return Ok(()),
            Some("RepeatConstantly") => None,
            Some("Repeat") => Some(number(repeat, "repeatCount")?),
            _ => bail!("unknown repeat mode"),
        };
        let gap = match text(repeat, "delayMode") {
            Some("Random") => Step::RandomDelay(
                number(repeat, "randomDelayFrom")?,
                number(repeat, "randomDelayTo")?,
            ),
            Some("Constant") => Step::Delay(number(repeat, "delay")?),
            _ => bail!("unknown repeat delay"),
        };
        self.repeated(count, gap, toggle)
    }

    pub fn with_release(&mut self, read: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let press = std::mem::take(&mut self.steps);
        let result = read(self);
        let release = std::mem::replace(&mut self.steps, press);
        if let Err(error) = result {
            // Charge partially decoded rows to the document budget.
            self.steps.extend(release);
            return Err(error);
        }
        self.phased(release)
    }

    fn phased(&mut self, release: Vec<Step>) -> Result<()> {
        ensure!(!release.is_empty(), "empty release action");
        ensure!(
            self.steps.len() + release.len() + 3 <= MAX_ROWS,
            "too many rows after release"
        );
        self.steps.insert(0, Step::Part(MacroPart::Press));
        self.steps
            .extend([Step::Part(MacroPart::Hold), Step::Part(MacroPart::Release)]);
        self.steps.extend(release);
        Ok(())
    }

    fn repeated(&mut self, count: Option<u32>, gap: Step, toggle: bool) -> Result<()> {
        ensure!(!self.steps.is_empty(), "empty macro");
        let has_delay = !matches!(gap, Step::Delay(0) | Step::RandomDelay(0, 0));
        let Some(count) = count else {
            self.notes.push(if toggle {
                "Imported one pass. Choose “Toggle continuous playback” when assigning this macro."
            } else {
                "Imported one pass. Choose how to repeat it when assigning the macro."
            });
            if has_delay {
                self.push(gap)?;
            }
            return Ok(());
        };
        ensure!(
            (1..=Sequence::MAX_REPEATS).contains(&count),
            "invalid repeat count"
        );
        if count == 1 {
            return Ok(());
        }
        if self.point != [0, 0] && !self.absolute {
            self.notes
                .push("Repeated cursor offsets use the initial playback position on each pass.");
        }
        if has_delay {
            // Delay *between* passes, never after the final pass.
            let len = self.steps.len();
            ensure!(2 * len + 3 <= MAX_ROWS, "too many rows after repeat delay");
            self.push(Step::LoopStart(count - 1))?;
            self.push(gap)?;
            self.steps.extend_from_within(..len);
        } else {
            ensure!(
                self.steps.len() + 2 <= MAX_ROWS,
                "too many rows after repeat"
            );
            self.steps.insert(0, Step::LoopStart(count));
        }
        self.push(Step::LoopEnd)
    }

    pub fn legacy(&mut self, action: Node<'_, '_>) -> Result<()> {
        let body = child(action, "Macro").context("missing recorded events")?;
        for event in body.children().filter(Node::is_element) {
            // iCUE 4.33's CUE 1 importer reads delays and movement as XML
            // attributes but button names, scroll counts and keys as children.
            let sub = || {
                event
                    .attribute("SubType")
                    .context("missing event direction")
            };
            match event.tag_name().name() {
                "KeyboardEvent" => {
                    let keys = event
                        .children()
                        .filter(|n| n.has_tag_name("Key"))
                        .map(|key| key.text().unwrap_or_default().trim())
                        .take(33)
                        .collect::<Vec<_>>();
                    self.chord(&keys, sub()?)?;
                }
                "DelayEvent" => {
                    let ms = |tag| -> Result<u32> {
                        event
                            .attribute(tag)
                            .context("missing delay")?
                            .parse()
                            .context("invalid delay")
                    };
                    let step = if event.has_attribute("DelayLength") {
                        Step::Delay(ms("DelayLength")?)
                    } else {
                        Step::RandomDelay(ms("DelayLengthMin")?, ms("DelayLengthMax")?)
                    };
                    self.push(step)?;
                }
                "MouseButtonEvent" => {
                    let bit = match text(event, "Button") {
                        Some("Left") => 1,
                        Some("Right") => 2,
                        Some("Middle") => 4,
                        _ => bail!("unsupported mouse button"),
                    };
                    self.click(bit, sub()?)?;
                }
                "MouseScrollEvent" => {
                    self.scroll(number(event, "Horizontal")?, number(event, "Vertical")?)?;
                }
                "MouseMoveEvent" => {
                    let coordinate = |tag| -> Result<i32> {
                        event
                            .attribute(tag)
                            .context("missing cursor coordinate")?
                            .parse()
                            .context("invalid cursor coordinate")
                    };
                    let absolute = event
                        .attribute("Absolute")
                        .unwrap_or("false")
                        .parse::<bool>()
                        .context("invalid cursor mode")?;
                    self.position(absolute, [coordinate("X")?, coordinate("Y")?])?;
                }
                _ => bail!("unsupported CUE 1 event"),
            }
        }
        if text(action, "ChainedId")
            .is_some_and(|id| id != "{00000000-0000-0000-0000-000000000000}")
        {
            self.notes
                .push("A chained action was left in CUE. Only the recorded events were imported.");
        }
        let options = child(action, "RepeatOptions");
        if let Some(repeat) = options
            && text(repeat, "Mode") != Some("0")
        {
            let count = match text(repeat, "Mode") {
                Some("1") => Some(number(repeat, "AmountOfRepeats")?),
                Some("2") => None,
                _ => bail!("unknown CUE repeat mode"),
            };
            let gap = match text(repeat, "DelayMode") {
                Some("0") => Step::Delay(number(repeat, "Delay")?),
                Some("1") => Step::RandomDelay(
                    number(repeat, "RandomDelayFrom")?,
                    number(repeat, "RandomDelayTo")?,
                ),
                _ => bail!("unknown CUE repeat delay"),
            };
            self.repeated(count, gap, false)?;
        }
        let trigger = child(action, "ExecutionHints")
            .and_then(|n| text(n, "ExecEvent"))
            .unwrap_or("press");
        self.trigger(trigger, options.and_then(|n| text(n, "Mode")) == Some("2"))
    }
}

// Names serialized by iCUE (also present in per-key lighting tables).
fn usage(name: &str) -> Option<u8> {
    if let Some(id) = keycodes::modifier(name) {
        return Some(224 + id);
    }
    let key = match name {
        "MinusAndUnderscore" => "-",
        "EqualsAndPlus" => "=",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backslash" => "\\",
        "SemicolonAndColon" => ";",
        "ApostropheAndDoubleQuote" => "'",
        "GraveAccentAndTilde" => "`",
        "CommaAndLessThan" => ",",
        "PeriodAndBiggerThan" => ".",
        "SlashAndQuestionMark" => "/",
        "CapsLock" => "Caps Lock",
        "PrintScreen" => "Print Screen",
        "ScrollLock" => "Scroll Lock",
        "PauseBreak" => "Pause",
        "PageUp" => "Page Up",
        "PageDown" => "Page Down",
        "RightArrow" => "Right",
        "LeftArrow" => "Left",
        "DownArrow" => "Down",
        "UpArrow" => "Up",
        "NumLock" => "Num Lock",
        "KeypadSlash" => "Pad /",
        "KeypadAsterisk" => "Pad *",
        "KeypadMinus" => "Pad -",
        "KeypadPlus" => "Pad +",
        "KeypadEnter" => "Pad Enter",
        "KeypadPeriodAndDelete" => "Pad .",
        "NonUsBackslash" => "Non-US \\",
        "NonUsTilde" => "Non-US #",
        "Application" => "Menu",
        _ => {
            if let Some(digit) = name.strip_prefix("Keypad")
                && digit.len() == 1
                && digit.as_bytes()[0].is_ascii_digit()
            {
                return key_id(&format!("Pad {digit}"));
            }
            name
        }
    };
    key_id(key)
}
