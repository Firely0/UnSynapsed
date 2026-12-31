//! Resolve each requested class independently. Apply an entire bounded
//! list to a scratch copy so a bad target or a full loop list cannot
//! interrupt an earlier animation partway through handling one event.
use super::{
    Events, Hotkeys, Kind, Library, MAX_LOOPS, Pattern, Request, Track,
    commands::{Decision, Operation, Report, Source},
    playback::{Mode, Playback},
};
use std::{collections::BTreeSet, sync::Arc, time::Instant};

const INVALID: i32 = 87;
const MISSING: i32 = 1168;
const FULL: i32 = 8;
const KEYBOARD: u8 = Kind::Keyboard.bit();

fn base(name: &str) -> &str {
    name.strip_suffix("_Chroma").unwrap_or(name)
}

struct Dispatch<'a> {
    bank: &'a Library,
    now: Instant,
    request: Request<'a>,
    actions: Vec<Decision>,
}

impl Events {
    #[cfg(test)]
    pub(super) fn fire(
        &mut self,
        library: &Library,
        registered: u8,
        text: &str,
        now: Instant,
    ) -> i32 {
        self.fire_for(library, "", registered, text, now)
    }

    pub(in crate::chroma) fn fire_for(
        &mut self,
        bank: &Library,
        title: &str,
        registered: u8,
        text: &str,
        now: Instant,
    ) -> i32 {
        let mut report = Report {
            event: String::new(),
            result: INVALID,
            actions: Vec::new(),
            unmatched: registered,
        };
        if let Some(request) = Request::parse(text) {
            report.event = request.name.to_owned();
            let mut dispatch = Dispatch {
                bank,
                now,
                request,
                actions: Vec::new(),
            };
            let mut next = self.clone();
            next.hotkeys.advance(now, false);
            next.expire(bank, now);
            match dispatch.run(&mut next, title, registered) {
                Ok(missing) => {
                    next.follow_keyboard(bank, now);
                    *self = next;
                    report.result = if dispatch.actions.is_empty() {
                        MISSING
                    } else {
                        0
                    };
                    report.unmatched = missing;
                    report.actions = dispatch.actions;
                }
                Err(result) => report.result = result,
            }
        }
        let result = report.result;
        self.last = Some(Arc::new(report));
        result
    }

    fn stop_loops(&mut self, mask: u8, matches: impl Fn(&str) -> bool) {
        self.loops.retain_mut(|t| {
            if matches(&t.name) {
                t.kinds &= !mask;
            }
            t.kinds != 0
        });
    }
}

impl Dispatch<'_> {
    fn run(&mut self, events: &mut Events, title: &str, registered: u8) -> Result<u8, i32> {
        let name = base(self.request.name);
        if name.ends_with("_Haptic") {
            return Err(MISSING);
        }
        let requested = if self.request.keys.is_some() {
            if registered & KEYBOARD == 0 {
                return Err(INVALID);
            }
            KEYBOARD
        } else {
            registered
        };
        let mut fallback = self
            .request
            .fallback
            .map(|s| (base(s), Source::InlineFallback));
        let remaining = if let Some(rule) = self.bank.mapping(title, name) {
            let mut matched = 0;
            let mut selected = 0;
            for action in &rule.actions {
                let classes = action.classes & requested;
                selected |= classes;
                matched |= self.apply(
                    events,
                    &action.target,
                    classes,
                    Source::Mapping,
                    &action.playback,
                )?;
            }
            if !rule.fallback.is_empty() {
                fallback = Some((&rule.fallback, Source::ConfiguredFallback));
            }
            selected & !matched
        } else {
            requested
                & !self.apply(
                    events,
                    name,
                    requested,
                    Source::Default,
                    &Playback::default(),
                )?
        };
        if remaining != 0
            && let Some((name, source)) = fallback
        {
            return Ok(
                remaining & !self.apply(events, name, remaining, source, &Playback::default())?
            );
        }
        Ok(remaining)
    }

    fn apply(
        &mut self,
        events: &mut Events,
        name: &str,
        mask: u8,
        source: Source,
        playback: &Playback,
    ) -> Result<u8, i32> {
        if mask == 0 || (name.ends_with("_Haptic") && !playback.mode.is_stop()) {
            return Ok(0);
        }
        let mut held = 0;
        let mut decisions = Vec::<(u8, Operation)>::new();
        for kind in Kind::ALL {
            let bit = kind.bit();
            if mask & bit != 0
                && let Some(reason) = events.held(self.bank, kind, self.now, playback, name)
            {
                held |= bit;
                if let Some((bits, _)) = decisions.iter_mut().find(|(_, op)| *op == reason) {
                    *bits |= bit;
                } else {
                    decisions.push((bit, reason));
                }
            }
        }
        let applied = if held != mask {
            let chosen = self.select(events, name, mask & !held, source, playback)?;
            if chosen.0 != 0 {
                decisions.push(chosen);
            }
            chosen.0
        } else {
            0
        };
        for (classes, operation) in decisions {
            self.actions.push(Decision {
                source,
                target: name.to_owned(),
                classes,
                operation,
                saved_clips: self.bank.kinds(name) & classes,
            });
        }
        // An intentionally suppressed action must not start a fallback
        // on the same canvas, even if every class was suppressed.
        Ok(applied | held)
    }

    fn select(
        &self,
        events: &mut Events,
        name: &str,
        mask: u8,
        source: Source,
        playback: &Playback,
    ) -> Result<(u8, Operation), i32> {
        if playback.mode.is_stop() {
            if self.request.keys.is_some() {
                return Err(INVALID);
            }
            events.stop(self.bank, self.now, mask, playback.mode, name);
            return Ok((mask, Operation::Stop));
        }
        if name == "@ClearHotkeys" {
            if self.request.keys.is_some() {
                return Err(INVALID);
            }
            if mask & KEYBOARD != 0 {
                events.hotkeys = Hotkeys::default();
                events.health = None;
            }
            return Ok((mask & KEYBOARD, Operation::Stop));
        }
        let stop = match name {
            "@InRain_OFF" => Some("@Rain_ON".into()),
            "@Engine_Stop" => Some("@Engine_Start".into()),
            _ => name.strip_suffix("_OFF").map(|id| format!("{id}_ON")),
        };
        if let Some(target) = stop {
            if self.request.keys.is_some() {
                return Err(INVALID);
            }
            let matches = |s: &str| s == target || (name == "@InRain_OFF" && s == "@InRain_ON");
            let known = if Pattern::named(&target).is_some() {
                mask
            } else {
                self.bank.kinds(&target)
            };
            let classes = events
                .loops
                .iter()
                .filter(|t| matches(&t.name))
                .fold(known, |k, t| k | t.kinds)
                & mask;
            events.stop_loops(classes, matches);
            return Ok((classes, Operation::Stop));
        }
        let preset = Pattern::named(name);
        let kinds = if preset.is_some() {
            mask
        } else {
            self.bank.kinds(name) & mask
        };
        if kinds == 0 {
            return Ok((0, Operation::Play));
        }
        let origin = base(self.request.name);
        if playback.mode == Mode::Health || self.request.keys.is_some() {
            let custom = self.bank.clip(name, Kind::Keyboard);
            let color = |row: usize, col: usize| {
                if let Some(clip) = custom
                    && let Some(colors) = clip.colors(0)
                {
                    let (rows, cols) = clip.dimensions();
                    let border = usize::from(rows == 8);
                    return colors[(row + border) * cols + col + border];
                }
                preset.map_or([0; 3], |p| p.pixel(col as f32 / 21., row as f32 / 5., 0.))
            };
            if playback.mode == Mode::Health {
                if self.request.keys.is_some() {
                    return Err(INVALID);
                }
                events.health =
                    Some(super::health::Meter::new(playback, origin, name, color).ok_or(INVALID)?);
                return Ok((kinds, Operation::Health));
            }
            let keys = self.request.keys.ok_or(INVALID)?;
            let known = events
                .hotkeys
                .set(origin, name, keys, self.request.cooldown, color);
            return Ok((if known { kinds } else { 0 }, Operation::Hotkeys));
        }
        let mode = playback.mode.resolve(name);
        let mut track = Track {
            origin: origin.to_owned(),
            name: name.to_owned(),
            start: self.now,
            kinds,
            preset,
            wheel: None,
            playback: Playback {
                mode,
                ..playback.clone()
            },
            previous: Default::default(),
            paused: Default::default(),
            overrides: BTreeSet::new(),
        };
        // Keep the original playback contract for mappings, fallbacks and
        // canvases with a local clip, even if the client uses a stock name.
        if source == Source::Default
            && let Some(Pattern::Wheel(wheel)) = preset
        {
            let stock = kinds & !self.bank.kinds(name);
            if stock != 0 && !events.start_wheel(&track, stock, wheel) {
                return Err(FULL);
            }
            track.kinds &= !stock;
            if track.kinds == 0 {
                return Ok((kinds, Operation::Play));
            }
        }
        track.capture(self.bank, events);
        if mode == Mode::Idle {
            track.replace(&mut events.idle);
        } else if mode == Mode::Loop {
            events.stop_loops(kinds, |s| s == name);
            if events.loops.len() >= MAX_LOOPS {
                return Err(FULL);
            }
            events.loops.push(track);
        } else {
            if matches!(
                name,
                "@LockpickPicked" | "@LockpickFailure" | "@LockPickSuccess"
            ) {
                events.stop_loops(kinds, |s| s == "@LockpickStart");
            }
            if !events.begin_shot(self.bank, track) {
                return Err(FULL);
            }
        }
        Ok((kinds, Operation::Play))
    }
}
