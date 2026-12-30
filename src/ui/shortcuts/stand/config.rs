//! A stand profile carries a content ID. The settings themselves (including
//! authority to run anything) are only stored in this computer's preferences.
use super::*;
use crate::catalog::levels::{Flow, outputs::Key};
use crate::studio::Kind as LayerKind;
use ring::digest::{SHA256, digest};

pub(super) const BINDING: &str = "Customize\u{1f}Automations\u{1f}Local actions";
pub(super) fn hash(value: &impl Serialize) -> Option<String> {
    let bytes = serde_json::to_vec(value).ok()?;
    Some(
        digest(&SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum Kind {
    Chroma,
    Playback,
    Mic,
    Macro,
    Game,
    Shortcut,
}
impl Kind {
    pub(super) const ALL: [Self; 6] = [
        Self::Chroma,
        Self::Playback,
        Self::Mic,
        Self::Macro,
        Self::Game,
        Self::Shortcut,
    ];
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Playback => tr("Playback device"),
            Self::Mic => tr("Microphone"),
            Self::Chroma => "Chroma",
            Self::Game => tr("Launch Linked Games"),
            Self::Macro => tr("Macro"),
            Self::Shortcut => tr("Global Shortcut"),
        }
    }
    pub(super) fn flow(self) -> Option<Flow> {
        match self {
            Self::Mic => Some(Flow::Capture),
            Self::Playback => Some(Flow::Playback),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Action {
    Quick { light: Light, sync: bool },
    Scene(String),
    Endpoint(Key, String),
    Restore,
    Macro(String, [u8; 32]),
    Shortcut(Chord, String),
    Game(String, Launch),
    Pause,
}
impl Action {
    pub(super) fn fits(&self, kind: Kind, side: usize) -> bool {
        let valid =
            |s: &str| !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control);
        match self {
            Self::Quick { light: l, .. } => kind == Kind::Chroma && Quick::for_light(*l).is_some(),
            Self::Scene(name) => kind == Kind::Chroma && valid(name),
            Self::Endpoint(k, name) => kind.flow().is_some() && *k != [0; 32] && valid(name),
            Self::Restore => kind.flow().is_some() && side == 1,
            Self::Macro(name, rev) => kind == Kind::Macro && valid(name) && *rev != [0; 32],
            Self::Shortcut(chord, id) => {
                kind == Kind::Shortcut
                    && chord.valid()
                    && id.len() == 64
                    && id.bytes().all(|b| b.is_ascii_hexdigit())
            }
            Self::Game(id, p) => {
                kind == Kind::Game
                    && side == 0
                    && matches!(p, Launch::Program { .. })
                    && p.valid()
                    && valid(id)
            }
            Self::Pause => kind == Kind::Game && side == 1,
        }
    }
    pub(super) fn title(&self) -> String {
        match self {
            Self::Quick { light: l, .. } => tr(effect_name(l.effect)).into(),
            Self::Scene(name) => name.to_string(),
            Self::Endpoint(_, name) => name.clone(),
            Self::Restore => tr("Restore previous settings").into(),
            Self::Macro(s, _) => s.clone(),
            Self::Shortcut(chord, _) => chord.label(),
            Self::Game(_, program) => program.label(),
            Self::Pause => tr("Pause game (Esc)").into(),
        }
    }
}
// Stand choice IDs are saved in the local rule book. They aren't firmware
// effect IDs. In particular 11 is a stand-only two-color Starlight layer.
pub(super) struct Quick {
    pub id: u8,
    pub name: &'static str,
    pub layer: Option<LayerKind>,
}
impl Quick {
    const fn new(id: u8, name: &'static str, layer: Option<LayerKind>) -> Self {
        Self { id, name, layer }
    }
    const ALL: &[Self] = &[
        Self::new(4, FX[4], Some(LayerKind::Wave)),
        Self::new(3, FX[3], None),
        Self::new(10, FX[10], Some(LayerKind::Audio)),
        Self::new(2, FX[2], Some(LayerKind::Breathing)),
        Self::new(6, FX[6], Some(LayerKind::Breathing)),
        Self::new(11, "Starlight", Some(LayerKind::Starlight)),
        Self::new(1, FX[1], None),
        Self::new(8, FX[8], Some(LayerKind::Fire)),
        // Off has its own tab. Tidal was valid in older books but was
        // never a stand picker entry.
        Self::new(0, FX[0], None),
        Self::new(9, FX[9], Some(LayerKind::Tidal)),
    ];
    pub(super) fn available(&self) -> bool {
        self.layer != Some(LayerKind::Audio) || crate::meter::AVAILABLE
    }
    pub(super) fn choices() -> impl Iterator<Item = &'static Self> {
        Self::ALL
            .iter()
            .filter(|q| !matches!(q.id, 0 | 9) && q.available())
    }
    pub(super) fn for_light(light: Light) -> Option<&'static Self> {
        let spec = Self::ALL.iter().find(|q| q.id == light.effect)?;
        let valid = if spec.layer == Some(LayerKind::Starlight) {
            light.level <= 100
                && (1..=3).contains(&light.speed)
                && light.playback.is_default()
                && !light.random
        } else {
            light.valid_scene()
        };
        valid.then_some(spec)
    }
}
pub(super) fn effect_name(index: u8) -> &'static str {
    Quick::ALL
        .iter()
        .find(|q| q.id == index)
        .map_or("Unsupported", |q| q.name)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Item {
    pub kind: Kind,
    pub enabled: bool,
    pub events: [Option<Action>; 2],
}
impl Item {
    pub(super) fn empty(kind: Kind) -> Self {
        Self {
            kind,
            enabled: true,
            events: [None, None],
        }
    }
    pub(super) fn valid(&self) -> bool {
        self.events.iter().any(Option::is_some)
            && self
                .events
                .iter()
                .enumerate()
                .all(|(i, action)| action.as_ref().is_none_or(|a| a.fits(self.kind, i)))
            && (!matches!(self.events[1], Some(Action::Restore | Action::Pause))
                || self.events[0].is_some())
    }
}
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) struct Rules(pub(super) Vec<Item>);
impl Rules {
    pub(super) fn valid(&self) -> bool {
        let mut seen = BTreeSet::new();
        self.0
            .iter()
            .all(|item| seen.insert(item.kind) && item.valid())
    }
    pub(super) fn actions(&self, event: StandEvent) -> impl Iterator<Item = (Kind, &Action)> {
        self.0
            .iter()
            .filter(|x| x.enabled)
            .filter_map(move |x| Some((x.kind, x.events[event.index()].as_ref()?)))
    }
}
#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(in crate::ui) struct Book(pub(super) BTreeMap<String, Rules>);
impl Book {
    pub(in crate::ui) fn valid(&self) -> bool {
        self.0.len() <= 256
            && self
                .0
                .iter()
                .all(|(id, r)| r.valid() && hash(r).as_ref() == Some(id))
    }
    pub(in crate::ui) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
pub(super) fn eligible(action: &Destination) -> bool {
    !matches!(
        action,
        Destination::Combined(_)
            | Destination::MouseButton6 { .. }
            | Destination::HorizontalScroll { .. }
            | Destination::WheelButton(_)
            | Destination::Hypershift { .. }
            | Destination::Keymap { .. }
            | Destination::LocalKeymap { .. }
            | Destination::Macro {
                method: Playback::Toggle | Playback::Held | Playback::Queue,
                ..
            }
    ) && !matches!(
        action,
        Destination::Sensitivity {
            action: Adjustment::Clutch(_) | Adjustment::OnTheFly,
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headset_stand_routes_actions_by_edge_and_rejects_dangling_returns() {
        let mut r = Item::empty(Kind::Playback);
        r.events[1] = Some(Action::Restore);
        assert!(!r.valid());
        r.events[0] = Some(Action::Endpoint([4; 32], "Headphones".into()));
        assert!(r.valid());
        let mut p = Item::empty(Kind::Macro);
        p.events[0] = Some(Action::Macro("Push".into(), [3; 32]));
        let mut v = Rules(vec![p.clone(), r.clone()]);
        assert!(v.valid());
        assert_eq!(v.actions(StandEvent::Lift).count(), 2);
        assert_eq!(
            v.actions(StandEvent::Return).next(),
            Some((Kind::Playback, &Action::Restore))
        );
        v.0[1].enabled = false;
        assert_eq!(v.actions(StandEvent::Return).count(), 0);
        let key = hash(&v).unwrap();
        let book = Book(BTreeMap::from([(key.clone(), v.clone())]));
        assert!(book.valid());
        v.0[0].enabled = false;
        assert!(!Book(BTreeMap::from([(key, v.clone())])).valid());
        v.0.push(p);
        assert!(!v.valid());
        r.events[0] = Some(Action::Pause);
        assert!(!r.valid());
    }
}
