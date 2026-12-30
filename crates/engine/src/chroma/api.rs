//! One REST instance per SDK registration. Effects are local to a session,
//! not global presets. A PUT applies a frame. The optional event endpoint
//! addresses only registered in-memory animations.
use super::{
    Feed, Kind,
    address::{Effect, Endpoint},
};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

pub(super) const EXPIRY: Duration = Duration::from_secs(15);
const MAX_EFFECTS: usize = 4096;
const MAX_EFFECT_BYTES: usize = 4 * 1024 * 1024;
const MAX_GROUP: usize = 256;
const BAD_PARAMETER: i32 = 87;
const NOT_FOUND: i32 = 1168;
const NOT_SUPPORTED: i32 = 50;
const DEVICE_NOT_AVAILABLE: i32 = 4319;
const OUT_OF_MEMORY: i32 = 8;

pub(super) struct Session {
    feed: Feed,
    pub id: u64,
    kinds: BTreeSet<Kind>,
    report_routing: bool,
    effects: BTreeMap<String, Effect>,
    effect_bytes: usize,
    pub last: Instant,
    tick: u64,
    closed: bool,
}

fn guid() -> Option<String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new().fill(&mut bytes).ok()?;
    bytes[6] = bytes[6] & 15 | 0x40;
    bytes[8] = bytes[8] & 63 | 0x80;
    let id = format!("{:032X}", u128::from_be_bytes(bytes));
    Some(format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    ))
}

fn result(code: i32) -> Value {
    json!({"result":code})
}

impl Session {
    pub fn open(feed: &Feed, info: &Value) -> Option<Self> {
        let title = info["title"].as_str()?.trim();
        if !super::control::valid_title(title) {
            return None;
        }
        let game = match info["category"].as_str()? {
            "game" => true,
            "application" => false,
            _ => return None,
        };
        let devices = info["device_supported"]
            .as_array()
            .filter(|d| !d.is_empty() && d.len() <= 6)?;
        let kinds = devices
            .iter()
            .map(|name| Kind::parse(name.as_str()?))
            .collect::<Option<BTreeSet<_>>>()?;
        let mask = kinds.iter().fold(0, |bits, kind| bits | kind.bit());
        let id = feed.state().register(title.into(), game, mask);
        Some(Self {
            feed: feed.clone(),
            id,
            kinds,
            report_routing: info["unsynapsed_routing"].as_u64() == Some(1),
            effects: BTreeMap::new(),
            effect_bytes: 0,
            last: Instant::now(),
            tick: 0,
            closed: false,
        })
    }

    pub fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            let mut state = self.feed.state();
            if state.editor.upgrade().is_some_and(|g| g.owner == self.id) {
                state.disconnect_editor();
            }
            state.clients.remove(&self.id);
            state.remove_haptic_client(self.id);
            drop(state);
            self.effects.clear();
            self.effect_bytes = 0;
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.closed || now.saturating_duration_since(self.last) >= EXPIRY
    }

    pub fn command(&mut self, method: &str, path: &str, body: &Value) -> Value {
        let now = Instant::now();
        if self.expired(now) {
            self.close();
            return result(NOT_FOUND);
        }
        let Some(suffix) = path.strip_prefix("/chromasdk") else {
            return result(BAD_PARAMETER);
        };
        let response = match (method, suffix) {
            ("DELETE", "" | "/") => {
                self.close();
                Some(result(0))
            }
            ("POST", "/event") => body["name"].as_str().and_then(|text| {
                let mut state = self.feed.state();
                if text.is_empty() && state.clients.get(&self.id)?.haptic_source {
                    state.haptic_event(self.id, text, now);
                    return Some(result(0));
                }
                state.settle_wheels(now, 0);
                let library = state.library.clone();
                let client = state.clients.get_mut(&self.id)?;
                let rgb =
                    client
                        .events
                        .fire_for(&library, &client.title, client.registered, text, now);
                state.settle_wheels(now, 0);
                if matches!(rgb, 0 | NOT_FOUND) && state.haptic_event(self.id, text, now) {
                    return Some(result(0));
                }
                Some(result(rgb))
            }),
            ("GET" | "PUT", "/editor") => self.feed.editor_request(self.id, method, body),
            ("GET", "/status") => self.status(),
            ("GET", endpoint) => endpoint.strip_prefix('/').and_then(|path| self.query(path)),
            ("PUT", "/heartbeat") => {
                if let Some(focus) = body.get("foreground") {
                    let Some(value) = focus.as_bool() else {
                        return result(BAD_PARAMETER);
                    };
                    let mut state = self.feed.state();
                    // A renewal after a gap only qualifies future events.
                    state.settle_wheels(now, 0);
                    if let Some(client) = state.clients.get_mut(&self.id) {
                        let expired = client.focus_expired(now);
                        client.foreground = value;
                        client.focus_reported = true;
                        client.last_focus = Some(now);
                        if !value || expired {
                            state.cancel_haptics(self.id);
                        }
                    }
                    state.settle_wheels(now, 0);
                }
                self.tick += 1;
                Some(json!({"tick":self.tick}))
            }
            ("PUT" | "DELETE", "/effect") => self.stored(body, method == "DELETE"),
            ("PUT", "/effect/remove") => self.stored(body, true),
            ("POST" | "PUT", endpoint) => endpoint
                .strip_prefix('/')
                .and_then(|path| self.draw(path, body, method == "POST")),
            _ => None,
        };
        if let Some(v) = response {
            self.last = now;
            v
        } else {
            result(BAD_PARAMETER)
        }
    }

    fn status(&self) -> Option<Value> {
        // Read the grant and the matching inventory in one snapshot. The
        // native client's bounded reply parser expects a flat object.
        let mut state = self.feed.state();
        let status = state.availability(self.id)?;
        let [
            keyboards,
            mice,
            headsets,
            mats,
            keypads,
            systems,
            speakers,
            links,
        ] = state.inventory.counts_by_type(status.mask);
        drop(state);
        Some(json!({
            "result": 0,
            "active": status.active,
            "connected": status.mask != 0,
            "connected_mask": status.mask,
            "enabled": status.enabled,
            "access": status.access,
            "count_keyboard": keyboards,
            "count_mouse": mice,
            "count_headset": headsets,
            "count_mousepad": mats,
            "count_keypad": keypads,
            "count_system": systems,
            "count_speaker": speakers,
            "count_link": links,
        }))
    }

    fn query(&self, path: &str) -> Option<Value> {
        let (kind, models) = match Endpoint::parse(path, &self.kinds)? {
            Endpoint::Desktop => return Some(result(NOT_SUPPORTED)),
            Endpoint::Device(_, []) => return Some(result(DEVICE_NOT_AVAILABLE)),
            Endpoint::Device(kind, models) => (kind, models),
            _ => return None,
        };
        let mut state = self.feed.state();
        let (_, visible) = state.status_for(self.id)?;
        let count = if visible & kind.bit() != 0 {
            state.inventory.count(models)
        } else {
            0
        };
        Some(
            json!({"result":0,"type":super::address::device_type(kind,models[0]),"connected":count}),
        )
    }

    // The optional native client can have a running player for each
    // canvas. Identify a successful publication by its logical routes,
    // never by the currently attached or permitted physical devices.
    fn publication(&self, applied: bool, effect: &Effect) -> Value {
        if !applied {
            return result(NOT_SUPPORTED);
        }
        if self.report_routing {
            let mask = effect
                .addresses()
                .fold(0, |mask, address| mask | address.0.bit());
            return json!({"result":0,"published_mask":mask});
        }
        result(0)
    }

    fn draw(&mut self, path: &str, body: &Value, store: bool) -> Option<Value> {
        let endpoint = Endpoint::parse(path, &self.kinds)?;
        if matches!(endpoint, Endpoint::Device(_, [])) {
            return Some(result(DEVICE_NOT_AVAILABLE));
        }
        let parse = |v| {
            let effect = endpoint.decode(&self.kinds, v)?;
            if matches!(effect, Effect::Reactive(..))
                && !self.feed.state().clients.get(&self.id)?.reactive.eligible
            {
                return None;
            }
            Some(effect)
        };
        if !store {
            let effect = parse(body)?;
            let mut state = self.feed.state();
            let applied = state.clients.get_mut(&self.id)?.publish(&effect);
            state.settle_wheels(Instant::now(), 0);
            return Some(self.publication(applied, &effect));
        }
        let group = body.get("effects");
        if group.is_some()
            && (body.get("effect").is_some() || matches!(endpoint, Endpoint::Unity(..)))
        {
            return None;
        }
        let defs = match group {
            Some(group) => group.as_array()?.as_slice(),
            None => std::slice::from_ref(body),
        };
        if defs.is_empty() || defs.len() > MAX_GROUP {
            return None;
        }
        if self.effects.len() + defs.len() > MAX_EFFECTS {
            return Some(result(OUT_OF_MEMORY));
        }
        // Reserve the entire group or none of it, including Desktop effects
        // spanning several classes. PUTs do not use the stored effect budget.
        let mut bytes = self.effect_bytes;
        let mut effects = Vec::with_capacity(defs.len());
        for def in defs {
            let effect = parse(def)?;
            bytes += effect.bytes();
            if bytes > MAX_EFFECT_BYTES {
                return Some(result(OUT_OF_MEMORY));
            }
            effects.push((guid()?, effect));
        }
        let mut results = Vec::with_capacity(defs.len());
        for (id, effect) in effects {
            results.push(json!({"id":&id,"result":0}));
            self.effects.insert(id, effect);
        }
        self.effect_bytes = bytes;
        if group.is_some() {
            Some(json!({"results":results}))
        } else {
            results.pop()
        }
    }

    fn stored(&mut self, body: &Value, delete: bool) -> Option<Value> {
        // Unity's EffectIdentifierInput serializes the unused field as null.
        let group = body.get("ids").filter(|v| !v.is_null());
        let single = body.get("id").filter(|v| !v.is_null());
        let ids = match (group, single) {
            (Some(v), None) => v.as_array()?.as_slice(),
            (None, Some(id)) => std::slice::from_ref(id),
            _ => return None,
        };
        if ids.is_empty() || ids.len() > MAX_GROUP {
            return None;
        }
        let keys = ids
            .iter()
            .map(|v| Some(v.as_str().filter(|s| s.len() == 36)?.to_ascii_uppercase()))
            .collect::<Option<Vec<_>>>()?;
        let mut feed = self.feed.state();
        let client = feed.clients.get_mut(&self.id)?;
        let mut results = Vec::with_capacity(keys.len());
        for id in keys {
            let reply = if delete {
                if let Some(effect) = self.effects.remove(&id) {
                    self.effect_bytes -= effect.bytes();
                    result(0)
                } else {
                    result(NOT_FOUND)
                }
            } else if let Some(effect) = self.effects.get(&id) {
                self.publication(client.publish(effect), effect)
            } else {
                result(NOT_FOUND)
            };
            results.push(reply);
        }
        feed.settle_wheels(Instant::now(), 0);
        if group.is_some() {
            Some(json!({"results":results}))
        } else {
            results.pop()
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

#[test]
fn exceeding_the_stored_id_quota_is_atomic_and_does_not_block_direct_frames() {
    use super::testing::{color, registration};
    let feed = Feed::default();
    let mut app = Session::open(&feed, &registration("Groups", "game")).unwrap();
    let path = "/chromasdk/keyboard";
    let group = json!({"effects": vec![color(7); MAX_GROUP]});
    let mut first = None;
    for _ in 0..MAX_EFFECTS / MAX_GROUP {
        let result = app.command("POST", path, &group);
        first.get_or_insert_with(|| result["results"][0]["id"].clone());
    }
    assert_eq!(app.effects.len(), MAX_EFFECTS);
    assert_eq!(
        app.command("POST", path, &color(7))["result"],
        OUT_OF_MEMORY
    );
    assert_eq!(app.command("PUT", path, &color(7))["result"], 0);
    assert_eq!(
        app.command(
            "DELETE",
            "/chromasdk/effect",
            &json!({"id": first.unwrap()})
        )["result"],
        0
    );
    let before = (app.effects.len(), app.effect_bytes);
    assert_eq!(app.command("POST", path, &group)["result"], OUT_OF_MEMORY);
    assert_eq!((app.effects.len(), app.effect_bytes), before);
    assert_eq!(app.command("POST", path, &color(7))["result"], 0);
}
