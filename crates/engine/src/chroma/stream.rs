//! One transient Chroma Link grant per running stream. This object only
//! samples colors. It cannot open a connection, select a light or start
//! playback, and is never part of a saved scene or device preference.
use crate::chroma::{Feed, Frame, Kind};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct GameLink(Mutex<Option<(Feed, u64)>>);

impl GameLink {
    pub fn follow(&self, feed: Option<&Feed>) {
        if let Ok(mut grant) = self.0.lock() {
            *grant = feed.and_then(|f| Some((f.clone(), f.generation()?)));
        }
    }

    // Check service identity even if the light was suspended through a
    // complete stop/restart. A fresh listener always needs a fresh grant.
    fn selected<T>(&self, read: impl FnOnce(&Feed, u64) -> Option<T>) -> Option<T> {
        let mut grant = self.0.lock().ok()?;
        let (feed, generation) = grant.as_ref()?;
        let selected = read(feed, *generation);
        if selected.is_none() {
            *grant = None;
        }
        selected
    }

    pub fn enabled(&self) -> bool {
        self.selected(|feed, id| feed.generation().filter(|&now| now == id))
            .is_some()
    }

    pub fn frame(&self) -> Option<Arc<Frame>> {
        // The snapshot has already applied priority, exclusions and pause.
        // A device-specific request must never spill onto another stream.
        let snapshot = self.selected(Feed::snapshot_for)?;
        Some(snapshot.get(Kind::Link)?.frame.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chroma::{
        Inventory, Policy, Rules,
        testing::{registration, send, with_server},
    };
    use serde_json::{Value, json};

    #[test]
    fn grants_only_follow_link_for_the_current_stream_and_honor_game_policy() {
        let room = GameLink::default();
        let other = GameLink::default();
        room.follow(Some(&Feed::default()));
        assert!(!room.enabled());
        let stopped = GameLink(Mutex::new(Some((Feed::default(), 0))));
        assert!(!stopped.enabled() && stopped.frame().is_none());
        with_server(|feed, discovery| {
            let r = send(
                discovery,
                "POST",
                "/razer/chromasdk",
                &registration("Arena", "game"),
            );
            let port = r["sessionid"].as_u64().unwrap() as u16;
            let rgb = json!({"effect":"CHROMA_STATIC","param":{"color":0x3366cc}});
            let put = |path| assert_eq!(send(port, "PUT", path, &rgb)["result"], 0);
            room.follow(Some(feed));
            assert!(room.enabled());
            put("/chromasdk/keyboard");
            put("/chromasdk/devid=0201203B-62F3-4C50-83DD-598BABD208E0");
            assert!(room.frame().is_none());
            put("/chromasdk/chromalink");
            assert_eq!(room.frame().unwrap().zone(0, 0, 1), [0xcc, 0x66, 0x33]);
            let stale = feed.generation().unwrap().wrapping_sub(1);
            let paused_stream = GameLink(Mutex::new(Some((feed.clone(), stale))));
            assert!(paused_stream.frame().is_none() && !paused_stream.enabled());
            assert!(other.frame().is_none());
            let links = || {
                let mut inventory = Inventory::default();
                inventory.include(Kind::Link);
                inventory
            };
            for policy in [
                Policy {
                    paused: true,
                    ..Default::default()
                },
                Policy {
                    excluded: Kind::Link.bit(),
                    ..Default::default()
                },
            ] {
                feed.configure(links(), &Rules::from([("Arena".into(), policy)]));
                assert!(room.frame().is_none());
                feed.configure(links(), &Rules::new());
                assert!(room.frame().is_some());
            }
            room.follow(None);
            assert!(!room.enabled() && room.frame().is_none());
            other.follow(Some(feed));
            assert!(other.frame().is_some());
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
            assert!(room.frame().is_none() && other.frame().is_none());
        });
    }
}
