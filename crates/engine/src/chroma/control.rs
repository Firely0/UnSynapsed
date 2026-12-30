//! Per-class arbitration. An application may report that it has focus, but
//! only the user can grant priority or give up a class. Titles identify
//! preferences, never a process, executable, device or file.
use super::{Client, Feed, Inventory, Kind, State};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Keyboard,
        Self::Mouse,
        Self::Headset,
        Self::Mousepad,
        Self::Keypad,
        Self::Link,
    ];
    // APPINFOTYPE::SupportedDevice, not the unrelated DEVICE_INFO_TYPE.
    pub const fn bit(self) -> u8 {
        match self {
            Self::Keyboard => 1,
            Self::Mouse => 2,
            Self::Headset => 4,
            Self::Mousepad => 8,
            Self::Keypad => 16,
            Self::Link => 32,
        }
    }
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub priority: bool,
    pub paused: bool,
    pub excluded: u8,
}
pub type Rules = BTreeMap<String, Policy>;
pub const MAX_RULES: usize = 128;
pub(super) fn valid_title(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= 64
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
pub fn valid_rules(rules: &Rules) -> bool {
    rules.len() <= MAX_RULES
        && rules
            .iter()
            .all(|(title, p)| valid_title(title) && p.excluded & !63 == 0)
}

#[derive(Debug)]
pub struct AppInfo {
    pub title: String,
    pub requested: u8,
    pub sending: u8,
    pub foreground: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Availability {
    pub(super) active: bool,
    pub(super) mask: u8,
    pub(super) enabled: bool,
    pub(super) access: bool,
}

impl State {
    pub(super) fn ordered(&self) -> Vec<(u64, &Client, u8)> {
        let mut ordered = Vec::with_capacity(self.clients.len());
        for (&id, c) in &self.clients {
            let policy = self.rules.get(&c.title).copied().unwrap_or_default();
            let allowed = if policy.paused {
                0
            } else {
                c.registered & !policy.excluded
            };
            ordered.push((id, c, allowed));
        }
        ordered.sort_unstable_by_key(|&(id, c, _)| {
            (
                self.rules.get(&c.title).is_some_and(|p| p.priority),
                c.foreground,
                c.game,
                id,
            )
        });
        ordered
    }

    pub(super) fn status_for(&self, id: u64) -> Option<(bool, u8)> {
        self.availability(id).map(|s| (s.active, s.mask))
    }

    pub(super) fn availability(&self, id: u64) -> Option<Availability> {
        let now = Instant::now();
        let mut available = self.clients.get(&id)?.registered;
        let mut claimed = BTreeSet::new();
        if let Some(test) = &self.preview
            && test.active(now)
        {
            available &= !test.kind().bit();
        }
        for (owner, source, allowed) in self.ordered().into_iter().rev() {
            if owner == id {
                // A game may wait for focus before it sends its first frame.
                // A grant on a disconnected class is enough for active,
                // but access requires a grant on a connected device.
                let mask = self.inventory.classes & allowed;
                let access = self.inventory.has_unclaimed(allowed & available, &claimed);
                return Some(Availability {
                    active: access || allowed & available & !self.inventory.classes != 0,
                    mask,
                    enabled: !self.rules.get(&source.title).is_some_and(|p| p.paused),
                    access,
                });
            }
            // Registering a class doesn't occupy it. Higher-priority
            // owners can only suppress frames they currently cover.
            for &super::Address(kind, model) in source.frames.keys() {
                if available & allowed & kind.bit() == 0 {
                    continue;
                }
                if let Some(model) = model {
                    claimed.insert(model);
                } else {
                    available &= !kind.bit();
                }
            }
            for kind in Kind::ALL {
                if available & allowed & kind.bit() != 0
                    && source.events.visible(&self.library, kind, now)
                {
                    available &= !kind.bit();
                }
            }
        }
        None
    }
}

impl Feed {
    /// Receives an inventory snapshot. SDK clients cannot trigger enumeration.
    pub fn configure(&self, inventory: Inventory, rules: &Rules) {
        let mut state = self.state();
        state.inventory = inventory;
        if state
            .preview
            .as_ref()
            .is_some_and(|p| state.inventory.classes & p.kind().bit() == 0)
        {
            state.preview = None;
        }
        if state.rules != *rules {
            // A paused or reassigned client needs a fresh invitation.
            if let Some(grant) = state.editor.upgrade()
                && let Some(c) = state.clients.get(&grant.owner)
                && rules.get(&c.title) != state.rules.get(&c.title)
            {
                state.disconnect_editor();
            }
            state.rules.clone_from(rules);
        }
    }
    pub fn applications(&self) -> Vec<AppInfo> {
        let state = self.state();
        let current = state.snapshot();
        state
            .ordered()
            .into_iter()
            .rev()
            .map(|(id, c, _)| AppInfo {
                title: c.title.clone(),
                requested: c.registered,
                sending: current
                    .0
                    .iter()
                    .filter(|(_, paint)| paint.owners().any(|owner| owner == id))
                    .fold(0, |mask, (address, _)| mask | address.0.bit()),
                foreground: c.foreground,
                warning: c.warning.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chroma::{
        api::Session,
        testing::{color, registration},
    };
    use serde_json::{Value, json};
    #[test]
    fn device_queries_use_physical_counts_only_for_registered_visible_models() {
        let feed = Feed::default();
        let inventory = || {
            let mut devices = Inventory::default();
            for pid in [
                0x0227, 0x0227, 0x0203, 0x0517, 0x020f, 0x0224, 0x0215, 0x0f09,
            ] {
                devices.add(&crate::catalog::PRODUCTS[&pid]);
            }
            devices
        };
        feed.configure(inventory(), &Rules::new());
        let mut game = Session::open(&feed, &registration("Test", "game")).unwrap();
        let read = |c: &mut Session, guid: &str| {
            c.command("GET", &format!("/chromasdk/devid={guid}"), &Value::Null)
        };
        let huntsman = "f85e7473-8f03-45b6-a16e-ce26cb8d2441";
        let nommo = "45B308F2-CD44-4594-8375-4D5945AD880E";
        let hdk = "BB2E9C9B-B0D2-461A-BA52-230B5D6C3609";
        assert_eq!(
            read(&mut game, huntsman),
            json!({"result":0,"type":1,"connected":2})
        );
        assert_eq!(
            read(&mut game, nommo),
            json!({"result":0,"type":7,"connected":1})
        );
        assert_eq!(
            read(&mut game, "F2BEDFAF-A0FE-4651-9D41-B6CE603A3DDD"),
            json!({"result":0,"type":6,"connected":2})
        );
        assert_eq!(
            read(&mut game, hdk),
            json!({"result":0,"type":8,"connected":1})
        );
        assert_eq!(
            read(&mut game, "EB96AB11-E327-4BC0-B3E3-862BBB963B5D"),
            json!({"result":50})
        );
        assert_eq!(read(&mut game, ""), json!({"result":87}));
        let mut mouse_only = registration("Cursor", "game");
        mouse_only["device_supported"] = json!(["mouse"]);
        let mut mouse_only = Session::open(&feed, &mouse_only).unwrap();
        assert_eq!(read(&mut mouse_only, huntsman), json!({"result":87}));
        assert_eq!(read(&mut mouse_only, hdk), json!({"result":87}));
        feed.configure(
            inventory(),
            &Rules::from([(
                "Test".into(),
                Policy {
                    excluded: 1,
                    ..Default::default()
                },
            )]),
        );
        assert_eq!(read(&mut game, huntsman)["connected"], 0);
        assert_eq!(read(&mut game, nommo)["connected"], 1);
        feed.configure(Inventory::default(), &Rules::new());
        assert_eq!(read(&mut game, nommo)["connected"], 0);
        assert_eq!(read(&mut game, hdk)["connected"], 0);
        assert!(!feed.snapshot().active());
    }

    #[test]
    fn connected_counts_follow_session_grants_and_device_types() {
        let feed = Feed::default();
        let inventory = || {
            let mut inventory = crate::chroma::testing::selector_inventory();
            inventory.include(Kind::Link);
            inventory.include(Kind::Link); // The same presence-only route.
            inventory
        };
        let open = |title, devices: Value| {
            let mut app = registration(title, "game");
            app["device_supported"] = devices;
            Session::open(&feed, &app).unwrap()
        };
        let read = |c: &mut Session| {
            let status = c.command("GET", "/chromasdk/status", &Value::Null);
            assert_eq!(status["result"], 0);
            [
                "count_keyboard",
                "count_mouse",
                "count_headset",
                "count_mousepad",
                "count_keypad",
                "count_system",
                "count_speaker",
                "count_link",
            ]
            .map(|field| status[field].as_u64().unwrap())
        };
        let mut all = Session::open(&feed, &registration("All", "game")).unwrap();
        let mut link = open("Link", json!(["chromalink"]));
        let mut keys = open("Keys", json!(["keyboard", "headset"]));
        feed.configure(inventory(), &Rules::new());
        assert_eq!(read(&mut all), [2, 1, 1, 1, 1, 2, 2, 2]);
        assert_eq!(read(&mut link), [0, 0, 0, 0, 0, 1, 1, 2]);
        assert_eq!(read(&mut keys), [2, 0, 1, 0, 0, 1, 1, 0]);
        feed.configure(
            inventory(),
            &Rules::from([
                (
                    "All".into(),
                    Policy {
                        excluded: Kind::Link.bit(),
                        ..Default::default()
                    },
                ),
                (
                    "Keys".into(),
                    Policy {
                        paused: true,
                        ..Default::default()
                    },
                ),
            ]),
        );
        assert_eq!(read(&mut all), [2, 1, 1, 1, 1, 1, 1, 0]);
        assert_eq!(read(&mut keys), [0; 8]);
        assert_eq!(read(&mut link), [0, 0, 0, 0, 0, 1, 1, 2]);
        let mut with_docks = inventory();
        for _ in 0..2 {
            with_docks.add_endpoint(Kind::Mouse);
            with_docks.add_endpoint(Kind::Link);
        }
        feed.configure(with_docks, &Rules::new());
        assert_eq!(read(&mut all), [2, 3, 1, 1, 1, 2, 2, 4]);
        assert_eq!(read(&mut link), [0, 0, 0, 0, 0, 1, 1, 4]);
        feed.configure(Inventory::default(), &Rules::new());
        assert_eq!(read(&mut all), [0; 8]);
        assert!(!feed.snapshot().active());
    }

    #[test]
    fn active_before_paint_and_connected_are_scoped_to_the_allowed_classes() {
        let feed = Feed::default();
        feed.configure(Inventory::classes(Kind::Headset.bit()), &Rules::new());
        let mut info = registration("A", "application");
        info["device_supported"] = json!(["mouse"]);
        let mut client = Session::open(&feed, &info).unwrap();
        let status = |c: &mut Session| c.command("GET", "/chromasdk/status", &Value::Null);
        assert_eq!(
            status(&mut client),
            json!({
                "result":0,"active":true,"connected":false,"connected_mask":0,"enabled":true,"access":false,
                "count_keyboard":0,"count_mouse":0,"count_headset":0,"count_mousepad":0,
                "count_keypad":0,"count_system":0,"count_speaker":0,"count_link":0
            })
        );
        feed.configure(Inventory::classes(63), &Rules::new());
        assert_eq!(status(&mut client)["connected_mask"], 2);
        let mut other = Session::open(&feed, &registration("B", "game")).unwrap();
        assert_eq!(status(&mut client)["active"], true);
        assert_eq!(
            other.command("PUT", "/chromasdk/keyboard", &color(1))["result"],
            0
        );
        assert_eq!(status(&mut client)["active"], true);
        assert_eq!(
            other.command("PUT", "/chromasdk/mouse", &color(2))["result"],
            0
        );
        assert_eq!(status(&mut client)["active"], false);
        assert_eq!(status(&mut other)["connected_mask"], 63);
        feed.configure(
            Inventory::classes(63),
            &Rules::from([(
                "B".into(),
                Policy {
                    excluded: 2,
                    ..Default::default()
                },
            )]),
        );
        assert_eq!(status(&mut client)["active"], true);
        assert_eq!(status(&mut other)["connected_mask"], 61);
        feed.configure(Inventory::classes(0), &Rules::new());
        assert_eq!(status(&mut other)["connected"], false);
    }

    #[test]
    fn access_needs_priority_on_a_connected_model_even_with_another_active_class() {
        use crate::catalog::PRODUCTS;
        let feed = Feed::default();
        let mut info = registration("Base", "application");
        info["device_supported"] = json!(["keyboard", "mouse"]);
        let base = Session::open(&feed, &info).unwrap();
        let mut game = Session::open(&feed, &registration("Game", "game")).unwrap();
        let keyboard = Kind::Keyboard.bit();
        let inventory = |extra: Option<Kind>| {
            let mut inv = Inventory::default();
            inv.add(&PRODUCTS[&0x0203]);
            if let Some(kind) = extra {
                inv.include(kind);
            }
            inv
        };
        let check = |active, mask, enabled, access| {
            assert_eq!(
                feed.state().availability(base.id),
                Some(Availability {
                    active,
                    mask,
                    enabled,
                    access
                })
            );
        };
        feed.configure(inventory(None), &Rules::new());
        check(true, keyboard, true, true);
        let model = "/chromasdk/devid=2EA1BB63-CA28-428D-9F06-196B88330BBB";
        assert_eq!(game.command("PUT", model, &color(7))["result"], 0);
        // A disconnected mouse still has priority. The one connected
        // model is covered, so active and connected do not imply access.
        check(true, keyboard, true, false);
        feed.configure(inventory(Some(Kind::Mouse)), &Rules::new());
        check(true, keyboard | Kind::Mouse.bit(), true, true);
        feed.configure(inventory(Some(Kind::Keyboard)), &Rules::new());
        check(true, keyboard, true, true);
        assert_eq!(
            game.command("PUT", "/chromasdk/keyboard", &color(8))["result"],
            0
        );
        check(true, keyboard, true, false);
        let policy = |paused, excluded| {
            Rules::from([(
                "Base".into(),
                Policy {
                    paused,
                    excluded,
                    ..Policy::default()
                },
            )])
        };
        feed.configure(inventory(None), &policy(false, Kind::Mouse.bit()));
        check(false, keyboard, true, false);
        feed.configure(inventory(None), &policy(false, 63));
        check(false, 0, true, false);
        feed.configure(inventory(None), &policy(true, 0));
        check(false, 0, false, false);
        let id = base.id;
        drop(base);
        assert!(feed.state().availability(id).is_none());
    }

    #[test]
    fn targeted_priority_blocks_only_the_covered_models() {
        use crate::catalog::PRODUCTS;
        let feed = Feed::default();
        let inventory = || {
            let mut inventory = Inventory::default();
            for pid in [0x0203, 0x0227, 0x0227] {
                inventory.add(&PRODUCTS[&pid]);
            }
            inventory
        };
        feed.configure(inventory(), &Rules::new());
        let mut app = registration("Base", "application");
        app["device_supported"] = json!(["keyboard"]);
        let mut base = Session::open(&feed, &app).unwrap();
        let mut game = Session::open(&feed, &registration("Game", "game")).unwrap();
        let id = base.id;
        let active = || feed.state().status_for(id).unwrap();
        let k = Kind::Keyboard.bit();
        assert_eq!(active(), (true, k));
        let first = "/chromasdk/devid=2EA1BB63-CA28-428D-9F06-196B88330BBB";
        let second = "/chromasdk/devid=F85E7473-8F03-45B6-A16E-CE26CB8D2441";
        assert_eq!(game.command("PUT", first, &color(1))["result"], 0);
        assert_eq!(active(), (true, k));
        assert_eq!(
            base.command("PUT", "/chromasdk/keyboard", &color(2))["result"],
            0
        );
        let owner = |pid| feed.snapshot().product(&PRODUCTS[&pid]).unwrap().owner;
        assert_eq!(owner(0x0203), game.id);
        assert_eq!(owner(0x0227), base.id);
        let stored = game.command("POST", second, &color(3));
        assert_eq!(active(), (true, k));
        assert_eq!(
            game.command("PUT", "/chromasdk/effect", &stored)["result"],
            0
        );
        assert_eq!(active(), (false, k));
        assert_eq!(owner(0x0227), game.id);
        let mut extra = inventory();
        extra.include(Kind::Keyboard);
        feed.configure(extra, &Rules::new());
        assert_eq!(active(), (true, k));
        feed.configure(
            inventory(),
            &Rules::from([(
                "Game".into(),
                Policy {
                    paused: true,
                    ..Policy::default()
                },
            )]),
        );
        assert_eq!(active(), (true, k));
        assert_eq!(owner(0x0203), base.id);
        feed.configure(inventory(), &Rules::new());
        assert_eq!(active(), (false, k));
        drop(game);
        assert_eq!(active(), (true, k));
    }

    #[test]
    fn priority_and_pause_survive_new_clients_without_discarding_background_colors() {
        let feed = Feed::default();
        let open = |title| Session::open(&feed, &registration(title, "game")).unwrap();
        let mut older = open("A");
        let mut newer = open("B");
        let paint = |s: &mut Session| {
            for path in ["/chromasdk/mouse", "/chromasdk/keyboard"] {
                assert_eq!(s.command("PUT", path, &color(1))["result"], 0);
            }
        };
        let owner = |kind| feed.snapshot().get(kind).unwrap().owner;
        paint(&mut older);
        paint(&mut newer);
        assert_eq!(owner(Kind::Mouse), newer.id);
        assert_ne!(
            older.command("PUT", "/chromasdk/heartbeat", &json!({"foreground":"true"}))["result"],
            0
        );
        assert_eq!(owner(Kind::Mouse), newer.id);
        older.command("PUT", "/chromasdk/heartbeat", &json!({"foreground":true}));
        assert_eq!(owner(Kind::Mouse), older.id);
        let policy = Policy {
            priority: true,
            excluded: 1,
            ..Default::default()
        };
        feed.configure(Inventory::classes(3), &Rules::from([("B".into(), policy)]));
        assert_eq!(owner(Kind::Mouse), newer.id);
        assert_eq!(owner(Kind::Keyboard), older.id);
        let apps = feed.applications();
        assert_eq!((apps[0].title.as_str(), apps[0].sending), ("B", 2));
        drop(newer);
        let mut reconnected = open("B");
        paint(&mut reconnected);
        assert_eq!(owner(Kind::Mouse), reconnected.id);
        feed.configure(
            Inventory::classes(3),
            &Rules::from([(
                "B".into(),
                Policy {
                    paused: true,
                    ..policy
                },
            )]),
        );
        assert_eq!(owner(Kind::Mouse), older.id);
        drop(older);
        assert!(!feed.snapshot().active());
        feed.configure(Inventory::classes(3), &Rules::new());
        assert_eq!(owner(Kind::Keyboard), reconnected.id);
    }
}
