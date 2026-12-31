//! Local Studio playback shared by explicitly chosen Aether and Hue streams.
//! The UI keeps the original for exact revision comparisons. A worker only
//! receives the enabled, eligible layers and a common clock, never a device
//! selection, a keyboard trigger, a screen sample or capture settings.
use super::room::live::Effect;
use crate::studio::{Kind, Layer, Timeline};
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    hash::RandomState,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

fn eligible(layer: &Layer) -> bool {
    layer.target.is_none()
        && layer.mask.is_empty()
        && layer.pixels.is_none()
        && layer.quick.is_none()
        && !layer.has_screen_data()
        && !layer.uses_keys()
        && layer.kind != Kind::Battery
        && (layer.kind != Kind::Audio || crate::meter::AVAILABLE)
}

#[derive(Clone, Copy)]
pub struct Review<'a> {
    original: &'a Timeline,
    total: usize,
    included: usize,
}

impl<'a> Review<'a> {
    pub fn new(original: &'a Timeline) -> Option<Self> {
        original.validate().ok()?;
        let active = original.layers.iter().filter(|l| l.enabled());
        let total = active.clone().count();
        let included = active.filter(|l| eligible(l)).count();
        (included > 0).then_some(Self {
            original,
            total,
            included,
        })
    }
    pub fn mixed(self) -> bool {
        self.total != self.included
    }
    pub fn counts(self) -> (usize, usize) {
        (self.included, self.total)
    }
    pub fn layers(self) -> impl Iterator<Item = (&'a str, bool)> {
        self.original
            .layers
            .iter()
            .filter(|l| l.enabled())
            .map(|l| (l.name.as_str(), eligible(l)))
    }
    fn project(self, phases: &RandomState) -> Timeline {
        let t = self.original;
        Timeline {
            length: t.length,
            level: t.level,
            layers: t
                .layers
                .iter()
                .filter(|l| l.enabled() && eligible(l))
                .cloned()
                .map(|mut layer| {
                    layer.choose_random_start(phases);
                    layer
                })
                .collect(),
            ..Default::default()
        }
    }
}

/// The default path still rejects mixed scenes. Only the reviewed path may
/// omit an enabled layer.
pub fn compatible(t: &Timeline) -> bool {
    Review::new(t).is_some_and(|r| !r.mixed())
}

#[derive(Debug)]
struct Revision {
    effect: Option<(u16, Effect)>,
    fully_global: bool,
    name: String,
    current: AtomicBool,
    start: Instant,
    phases: RandomState,
}

#[derive(Clone, Debug)]
pub struct Track {
    revision: Arc<Revision>,
    level: u8,
}

impl Track {
    pub fn effect(&self) -> Option<Effect> {
        self.revision.effect.map(|(_, effect)| effect)
    }

    pub fn level(&self) -> u8 {
        self.level
    }
    pub fn name(&self) -> &str {
        &self.revision.name
    }
    pub fn current(&self) -> bool {
        self.revision.current.load(Ordering::Acquire)
    }
    pub fn matches(&self, name: &str) -> bool {
        self.effect().is_none() && self.name() == name && self.current()
    }
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.revision, &other.revision)
    }
}

#[derive(Clone, Debug)]
pub struct Show {
    timeline: Timeline,
    track: Option<Track>,
    meter: Option<crate::meter::Selection>,
}

impl Show {
    fn new(timeline: Timeline, track: Option<Track>) -> Self {
        let meter = timeline
            .layers
            .iter()
            .any(|l| l.enabled() && l.kind == Kind::Audio)
            .then(crate::meter::Selection::current);
        Self {
            timeline,
            track,
            meter,
        }
    }

    pub(super) fn check_meter(&self) -> Result<()> {
        self.meter
            .as_ref()
            .map_or(Ok(()), crate::meter::Selection::check_network)
    }

    pub(super) fn meter(&self) -> Result<Option<crate::meter::Meter>> {
        self.meter
            .as_ref()
            .map(crate::meter::Selection::open_network)
            .transpose()
    }

    pub fn temporary(t: &Timeline) -> Result<Self> {
        let review = Review::new(t).filter(|r| !r.mixed());
        let Some(review) = review else {
            anyhow::bail!("Choose a Studio scene without device or key selections.");
        };
        Ok(Self::new(review.project(&RandomState::new()), None))
    }

    pub(crate) fn live(pid: u16, effect: Effect, timeline: &Timeline) -> Result<Self> {
        let mut show = Self::temporary(timeline)?;
        show.track = Some(Track {
            level: timeline.level,
            revision: Arc::new(Revision {
                effect: Some((pid, effect)),
                fully_global: false,
                name: effect.label().to_owned(),
                current: true.into(),
                start: Instant::now(),
                phases: RandomState::new(),
            }),
        });
        Ok(show)
    }

    pub(crate) fn fits(&self, pid: Option<u16>) -> bool {
        self.track
            .as_ref()
            .and_then(|t| t.revision.effect)
            .is_none_or(|(target, _)| Some(target) == pid)
    }

    pub(super) fn shortcut(&self) -> bool {
        self.track
            .as_ref()
            .is_some_and(|t| t.current() && t.revision.fully_global && t.effect().is_none())
    }

    pub(super) fn set_level(&mut self, level: u8) {
        self.timeline.level = level;
        if let Some(track) = &mut self.track {
            track.level = level;
        }
    }

    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }
    pub fn track(&self) -> Option<Track> {
        self.track.clone()
    }
    /// Presets start on the first frame. Named Studio effects use the
    /// original start for each additional lamp or area joining the scene.
    pub fn start(&self, local: Instant) -> Instant {
        self.track
            .as_ref()
            .filter(|t| t.effect().is_none())
            .map_or(local, |t| t.revision.start)
    }
    pub fn time(&self, local: Instant, now: Instant) -> u32 {
        let ms = now.saturating_duration_since(self.start(local)).as_millis();
        (ms % u128::from(self.timeline.length)) as u32
    }
}

struct Entry {
    original: Timeline,
    revision: Weak<Revision>,
}

impl Entry {
    fn invalidate(&self) {
        if let Some(live) = self.revision.upgrade() {
            live.current.store(false, Ordering::Release);
        }
    }
}

#[derive(Default)]
pub struct Scenes(BTreeMap<String, Entry>);

impl Scenes {
    /// Call on a successful edit, rename, removal or import. Never retarget
    /// an active worker. Recreating the same name cannot revive a revision.
    pub fn changed(&mut self, saved: &BTreeMap<String, Timeline>) {
        self.0.retain(|name, entry| {
            if saved.get(name) != Some(&entry.original) {
                entry.invalidate();
                false
            } else {
                entry.revision.strong_count() != 0
            }
        });
    }

    pub fn play(&mut self, name: &str, t: &Timeline) -> Result<Show> {
        let Some(review) = Review::new(t) else {
            anyhow::bail!("Choose a Studio scene without device or key selections.");
        };
        ensure!(
            !review.mixed(),
            "Choose a Studio scene without device or key selections."
        );
        Ok(self.reviewed(name, review))
    }

    pub fn reviewed(&mut self, name: &str, review: Review<'_>) -> Show {
        self.join(name, review, Instant::now())
    }

    fn join(&mut self, name: &str, review: Review<'_>, now: Instant) -> Show {
        self.0.retain(|_, entry| entry.revision.strong_count() != 0);
        let revision = self
            .0
            .get(name)
            .and_then(|entry| {
                if entry.original == *review.original {
                    entry.revision.upgrade()
                } else {
                    entry.invalidate();
                    None
                }
            })
            .unwrap_or_else(|| {
                let revision = Arc::new(Revision {
                    name: name.to_owned(),
                    effect: None,
                    fully_global: !review.mixed(),
                    current: true.into(),
                    start: now,
                    phases: RandomState::new(),
                });
                self.0.insert(
                    name.to_owned(),
                    Entry {
                        original: review.original.clone(),
                        revision: Arc::downgrade(&revision),
                    },
                );
                revision
            });
        Show::new(
            review.project(&revision.phases),
            Some(Track {
                revision,
                level: review.original.level,
            }),
        )
    }
}

#[cfg(test)]
mod tests;
