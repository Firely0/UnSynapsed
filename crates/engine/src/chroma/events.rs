//! Named game lighting. Event names are looked up only in a bounded,
//! already-decoded collection and the built-in vocabulary. They are never
//! file paths. Each session has its own idle, loop, one-shot and key layers.
//! https://doc.wyvrn.com/docs/wyvrn-sdk/cpp/#hotkeys
mod cooldown;
mod keys;
mod palette;
#[cfg(test)]
mod tests;

use super::{Address, Client, Feed, Frame, Kind, Paint, animation::Animation};
use keys::Hotkeys;
use palette::Pattern;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

pub mod files;
const MAX_LOOPS: usize = 32;
const PRESET_SHOT: Duration = Duration::from_millis(820);
pub const MAX_CLIPS: usize = 128;
pub const MAX_DECODED: usize = 64 * 1024 * 1024;

#[derive(Clone)]
struct Binding {
    clip: Arc<Animation>,
    // Reopening the shelf creates new Arcs, even for unchanged files.
    // Compare the verified content IDs without encoding planes on the UI thread.
    content: String,
}

#[derive(Clone, Default)]
pub struct Library(BTreeMap<String, BTreeMap<Kind, Binding>>);
impl Library {
    pub fn add(&mut self, name: &str, clip: Arc<Animation>) -> bool {
        let content = files::digest(&clip.encode());
        self.bind(name, clip, content)
    }
    fn bind(&mut self, name: &str, clip: Arc<Animation>, content: String) -> bool {
        if !clip_name(name) || self.clip(name, clip.kind()).is_some() {
            return false;
        }
        let mut used = clip.decoded_bytes();
        let mut count = 0;
        for file in self.0.values().flat_map(|kinds| kinds.values()) {
            used = used.saturating_add(file.clip.decoded_bytes());
            count += 1;
        }
        if used > MAX_DECODED || count >= MAX_CLIPS {
            return false;
        }
        self.0
            .entry(name.to_owned())
            .or_default()
            .insert(clip.kind(), Binding { clip, content });
        true
    }
    pub fn clips(&self) -> impl Iterator<Item = (&str, &Arc<Animation>)> {
        self.0
            .iter()
            .flat_map(|(name, map)| map.values().map(|binding| (name.as_str(), &binding.clip)))
    }
    pub fn clip(&self, name: &str, kind: Kind) -> Option<&Arc<Animation>> {
        Some(&self.0.get(name)?.get(&kind)?.clip)
    }
    fn content(&self, name: &str, kind: Kind) -> Option<&str> {
        Some(&self.0.get(name)?.get(&kind)?.content)
    }
    fn kinds(&self, name: &str) -> u8 {
        self.0
            .get(name)
            .map_or(0, |clips| clips.keys().fold(0, |mask, k| mask | k.bit()))
    }
}

impl Feed {
    /// A short, explicitly initiated light test. It cannot outlive the
    /// user's preview, their game-lighting grant or the time limit.
    pub fn audition(&self, clip: Arc<Animation>) -> Option<Preview> {
        let mut state = self.state();
        if !state.listening || state.inventory.classes & clip.kind().bit() == 0 {
            return None;
        }
        state.next += 1;
        let owner = state.next;
        state.preview = Some(Audition {
            owner,
            clip,
            start: Instant::now(),
            warning: None,
        });
        Some(Preview(self.clone(), owner))
    }
    pub fn library(&self) -> Arc<Library> {
        self.state().library.clone()
    }
    pub fn load_library(&self, library: Arc<Library>) {
        let mut state = self.state();
        if Arc::ptr_eq(&state.library, &library) {
            return;
        }
        let previous = std::mem::replace(&mut state.library, library.clone());
        let now = Instant::now();
        for client in state.clients.values_mut() {
            client.events.reconcile(&previous, &library, now);
        }
        // Release the old decoded planes outside the shared feed lock.
        drop(state);
    }
}

pub(super) struct Audition {
    pub(super) owner: u64,
    clip: Arc<Animation>,
    start: Instant,
    pub(super) warning: Option<String>,
}
impl Audition {
    pub(super) fn active(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) < Duration::from_secs(10)
    }
    pub(super) fn kind(&self) -> Kind {
        self.clip.kind()
    }
    pub(super) fn sample(&self, now: Instant) -> Option<Paint> {
        if !self.active(now) {
            return None;
        }
        let frame = self
            .clip
            .frame_at(now.saturating_duration_since(self.start), true)?;
        Some(Paint::new(self.owner, frame))
    }
}
pub struct Preview(Feed, u64);
impl Preview {
    pub fn status(&self) -> (bool, Option<String>) {
        let state = self.0.state();
        if let Some(t) = &state.preview
            && t.owner == self.1
        {
            return (t.active(Instant::now()), t.warning.clone());
        }
        (false, None)
    }
}
impl Drop for Preview {
    fn drop(&mut self) {
        let mut state = self.0.state();
        if state.preview.as_ref().is_some_and(|t| t.owner == self.1) {
            state.preview = None;
        }
    }
}

/// A saved clip is an animation, never a control or a command suffix.
pub fn clip_name(name: &str) -> bool {
    valid_name(name)
        // Leave room for the extra character in the matching _OFF.
        && (!name.ends_with("_ON") || name.chars().count() < 128)
        && !matches!(name, "@ClearHotkeys" | "@Engine_Stop")
        && !["_OFF", "_Haptic", "_Chroma"]
            .iter()
            .any(|s| name.ends_with(s))
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name.chars().count() <= 128
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c,';'|'/'|'\\'|'='|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}

struct Request<'a> {
    name: &'a str,
    fallback: Option<&'a str>,
    keys: Option<&'a str>,
    cooldown: i32,
}
impl<'a> Request<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        if text.len() > 512 || text.chars().count() > 128 || text.chars().any(char::is_control) {
            return None;
        }
        let mut parts = text.split(';');
        let name = parts.next()?;
        if !valid_name(name) {
            return None;
        }
        let (mut fallback, mut keys, mut cooldown) = (None, None, None);
        for item in parts {
            match item.split_once('=')? {
                ("fallback", s) if fallback.is_none() && valid_name(s) => fallback = Some(s),
                ("hotkeys", s) if keys.is_none() && !s.trim().is_empty() => keys = Some(s),
                ("hotkey_cooldown", n) if cooldown.is_none() => {
                    cooldown = Some(n.parse::<i32>().ok()?)
                }
                _ => return None,
            }
        }
        if cooldown.is_some_and(|n| n < -1 || keys.is_none()) {
            return None;
        }
        Some(Self {
            name,
            fallback,
            keys,
            cooldown: cooldown.unwrap_or(-1),
        })
    }
}

struct Track {
    name: String,
    start: Instant,
    kinds: u8,
    preset: Option<Pattern>,
    looped: bool,
    overrides: BTreeSet<Address>,
}
impl Track {
    fn remove_classes(tracks: &mut Vec<Self>, mask: u8) {
        tracks.retain_mut(|track| {
            track.kinds &= !mask;
            track.kinds != 0
        });
    }

    // An idle or one-shot replaces only the canvases it actually paints.
    // Each of these layers holds at most one track per class.
    fn replace(self, layer: &mut Vec<Self>) {
        Self::remove_classes(layer, self.kinds);
        layer.push(self);
    }

    fn active(&self, library: &Library, kind: Kind, now: Instant) -> bool {
        self.kinds & kind.bit() != 0
            && (self.looped
                || now.saturating_duration_since(self.start)
                    < library
                        .clip(&self.name, kind)
                        .map_or(PRESET_SHOT, |clip| clip.duration()))
    }

    fn picture(&self, library: &Library, kind: Kind, now: Instant) -> Option<Arc<Frame>> {
        let t = now.saturating_duration_since(self.start);
        if let Some(clip) = library.clip(&self.name, kind) {
            return clip.frame_at(t, self.looped);
        }
        Some(Arc::new(self.preset?.render(kind, t, self.looped)))
    }
}
#[derive(Default)]
pub(super) struct Events {
    idle: Vec<Track>,
    loops: Vec<Track>,
    shots: Vec<Track>,
    hotkeys: Hotkeys,
}

impl Client {
    pub(super) fn publish(&mut self, effect: &super::address::Effect) -> bool {
        if !effect.publish(&mut self.frames) {
            return false;
        }
        self.last_frame = Some(Instant::now());
        // A direct paint takes back its own canvases only. A partial
        // update remains underneath any event that is still playing.
        if !effect.partial() {
            self.events.cancel(effect);
        }
        true
    }
}

impl Events {
    // Changing a binding must neither start the replacement mid-event nor
    // disturb an unrelated layer, even on another canvas of the same event.
    // This includes switching between a preset and a user-supplied clip.
    fn reconcile(&mut self, previous: &Library, next: &Library, now: Instant) {
        let changed = |name: &str, kind| previous.content(name, kind) != next.content(name, kind);
        self.hotkeys.advance(now, false);
        self.hotkeys
            .retain(|source| !changed(source, Kind::Keyboard));
        for layer in [&mut self.idle, &mut self.loops, &mut self.shots] {
            layer.retain_mut(|track| {
                for kind in Kind::ALL {
                    if track.kinds & kind.bit() != 0 && changed(&track.name, kind) {
                        track.kinds &= !kind.bit();
                    }
                }
                track.kinds != 0
            });
        }
        // Rebind the clock to the new library even for identical content.
        // No old animation allocation should be retained by a session.
        self.follow_keyboard(next, now);
    }

    fn cancel(&mut self, effect: &super::address::Effect) {
        let mut mask = 0;
        let mut model_keyboard = false;
        for address in effect.addresses() {
            if address.1.is_none() {
                mask |= address.0.bit();
                continue;
            }
            model_keyboard |= address.0 == Kind::Keyboard;
            // Only existing tracks yield to a targeted frame. A later
            // one-shot can cover this model, then reveal the override.
            for track in self
                .idle
                .iter_mut()
                .chain(&mut self.loops)
                .chain(&mut self.shots)
            {
                if track.kinds & address.0.bit() != 0 {
                    track.overrides.insert(address);
                }
            }
        }
        if mask & Kind::Keyboard.bit() != 0 {
            // Direct publications, including the native animation player,
            // advance one keyboard frame per successful paint.
            self.hotkeys.advance(Instant::now(), true);
        } else if model_keyboard {
            // A model GUID can address multiple PIDs. One publication is
            // one frame, and other keyboards still follow the class clock.
            self.hotkeys.consume(1);
        }
        if mask == 0 {
            return;
        }
        for layer in [&mut self.idle, &mut self.loops, &mut self.shots] {
            Track::remove_classes(layer, mask);
        }
    }

    pub(super) fn fire(
        &mut self,
        library: &Library,
        registered: u8,
        text: &str,
        now: Instant,
    ) -> i32 {
        let Some(req) = Request::parse(text) else {
            return 87;
        };
        let keyboard = Kind::Keyboard.bit();
        if req.keys.is_some() && registered & keyboard == 0 {
            return 87;
        }
        // Settle the previous visible track before replacing it or
        // assigning a new cooldown. Sampling never mutates the clock.
        self.hotkeys.advance(now, false);
        let result = self.apply(library, registered, req, now);
        self.follow_keyboard(library, now);
        result
    }

    fn follow_keyboard(&mut self, library: &Library, now: Instant) {
        self.hotkeys.follow(
            library,
            self.shots.iter(),
            self.loops.iter().rev().chain(&self.idle),
            now,
        );
    }

    fn apply(&mut self, library: &Library, registered: u8, req: Request<'_>, now: Instant) -> i32 {
        let keyboard = Kind::Keyboard.bit();
        for event in std::iter::once(req.name).chain(req.fallback) {
            if event == "@ClearHotkeys" && req.keys.is_none() {
                self.hotkeys = Hotkeys::default();
                return 0;
            }
            if event.ends_with("_Haptic") {
                return 1168;
            }
            let name = event.strip_suffix("_Chroma").unwrap_or(event);
            let stop = match name {
                "@InRain_OFF" => Some("@Rain_ON".into()),
                "@Engine_Stop" => Some("@Engine_Start".into()),
                _ => name.strip_suffix("_OFF").map(|id| format!("{id}_ON")),
            };
            if let Some(stop) = stop {
                if req.keys.is_some() {
                    return 87;
                }
                if self
                    .loops
                    .iter()
                    .any(|t| t.name == stop && t.kinds & registered != 0)
                    || Pattern::named(&stop).is_some()
                    || library.kinds(&stop) & registered != 0
                {
                    // WYVRN pairs @InRain_OFF with @Rain_ON. The ordinary
                    // user-defined @InRain_ON pair shares the same stop.
                    self.loops.retain(|t| {
                        t.name != stop && !(name == "@InRain_OFF" && t.name == "@InRain_ON")
                    });
                    return 0;
                }
                continue;
            }
            let preset = Pattern::named(name);
            let kinds = if preset.is_some() {
                registered
            } else {
                library.kinds(name) & registered
            };
            if kinds == 0 {
                continue;
            }
            if let Some(names) = req.keys {
                if kinds & keyboard == 0 {
                    continue;
                }
                let custom = library.clip(name, Kind::Keyboard);
                self.hotkeys.set(name, names, req.cooldown, |row, col| {
                    if let Some(clip) = custom
                        && let Some(colors) = clip.colors(0)
                    {
                        let (rows, cols) = clip.dimensions();
                        let border = usize::from(rows == 8);
                        return colors[(row + border) * cols + col + border];
                    }
                    preset.map_or([0; 3], |p| p.pixel(col as f32 / 21., row as f32 / 5., 0.))
                });
                return 0;
            }
            // Explicit ON/OFF pairs also work for user clips named @Idle_*.
            let idle = name.starts_with("@Idle_") && !name.ends_with("_ON");
            let looped =
                idle || name.ends_with("_ON") || matches!(name, "@Engine_Start" | "@LockpickStart");
            let track = Track {
                name: name.into(),
                start: now,
                kinds,
                preset,
                looped,
                overrides: BTreeSet::new(),
            };
            if idle {
                track.replace(&mut self.idle);
            } else if looped {
                self.loops.retain(|t| t.name != name);
                if self.loops.len() >= MAX_LOOPS {
                    return 8;
                }
                self.loops.push(track);
            } else {
                if matches!(
                    name,
                    "@LockpickPicked" | "@LockpickFailure" | "@LockPickSuccess"
                ) {
                    self.loops.retain(|t| t.name != "@LockpickStart");
                }
                track.replace(&mut self.shots);
            }
            return 0;
        }
        1168
    }

    // Priority checks use the same track lifetimes as rendering without
    // constructing planes. Hotkeys alone leave the underlying class free.
    pub(super) fn visible(&self, library: &Library, kind: Kind, now: Instant) -> bool {
        self.track(library, kind, now).is_some()
    }

    fn track(&self, library: &Library, kind: Kind, now: Instant) -> Option<&Track> {
        self.shots
            .iter()
            .chain(self.loops.iter().rev())
            .chain(&self.idle)
            .find(|t| t.active(library, kind, now))
    }

    pub(super) fn overlay(
        &self,
        library: &Library,
        now: Instant,
        owner: u64,
        allowed: u8,
        frames: &mut BTreeMap<Address, Paint>,
    ) {
        if !self.shots.is_empty() || !self.loops.is_empty() || !self.idle.is_empty() {
            for kind in Kind::ALL {
                if allowed & kind.bit() == 0 {
                    continue;
                }
                if let Some(track) = self.track(library, kind, now)
                    && let Some(frame) = track.picture(library, kind, now)
                {
                    frames.retain(|address, paint| {
                        address.0 != kind
                            || (paint.owner == owner && track.overrides.contains(address))
                    });
                    frames.insert(Address(kind, None), Paint::new(owner, frame));
                }
            }
        }
        if allowed & Kind::Keyboard.bit() != 0
            && let Some(keys) = self.hotkeys.sample(now)
        {
            let address = Address(Kind::Keyboard, None);
            frames.entry(address).or_insert_with(|| {
                let frame =
                    Frame::from_plane(Kind::Keyboard, 6, 22, vec![[0; 3]; 132].into_boxed_slice())
                        .unwrap();
                Paint::new(owner, Arc::new(frame))
            });
            for (a, paint) in frames.iter_mut() {
                if a.0 == Kind::Keyboard
                    && let Some(f) = paint.frame.with_keys(&keys)
                {
                    paint.overlay(owner, f);
                }
            }
        }
    }
}
