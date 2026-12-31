//! Chelsea's /synapse endpoint supports one outstanding request. It
//! addresses a device type, so reject duplicate controllers even if one
//! of them has its own UnSynapsed editor.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const REQUEST_ID: u32 = 5426;
const MAX_PROFILES: usize = 256;

pub(super) trait Link {
    fn endpoint(&self) -> Endpoint;
    fn check(&self) -> Result<()>;
    fn exchange(&mut self, request: Value) -> Result<Value>;
    fn reconnect(&mut self) -> Result<()>;
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    app: String,
    profile: String,
}
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Profiles {
    // Opaque comparison token only. Do not retain serial numbers.
    identity: Unit,
    keys: Vec<Key>,
    pub(super) labels: Vec<String>,
    pub(super) current: usize,
    pub(super) dynamic: bool,
}

fn text<'a>(row: &'a Value, field: &str, empty: bool) -> Result<&'a str> {
    let value = row[field].as_str().ok_or(Problem::Unreadable)?;
    if (empty && value.is_empty())
        || (!value.trim().is_empty()
            && value.len() <= 512
            && value.chars().count() <= 160
            && !value.chars().any(|c| {
                c.is_control()
                    || matches!(
                        c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fffd}'
                    )
            }))
    {
        Ok(value)
    } else {
        Err(Problem::Unreadable)
    }
}
fn profile(row: &Value) -> Result<(Key, String)> {
    let key = Key {
        app: text(row, "applicationName", true)?.to_owned(),
        profile: text(row, "profileName", false)?.to_owned(),
    };
    let app = text(row, "applicationDisplayName", true)?.trim();
    let label = text(row, "profileDisplayName", false)?.trim();
    let display = if app.is_empty() {
        label.to_owned()
    } else {
        format!("{app} · {label}")
    };
    Ok((key, display))
}

fn rows(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .or_else(|| value["$values"].as_array())
        .filter(|list| (1..=MAX_PROFILES).contains(&list.len()))
        .map(Vec::as_slice)
        .ok_or(Problem::Unreadable)
}
fn identity(data: &Value, unit: Unit) -> Result<Unit> {
    let model = format!("{:04X}", unit.pid);
    let mut matched = None;
    for row in rows(data).map_err(|_| Problem::Controller)? {
        let kind = row["deviceType"].as_str().ok_or(Problem::Controller)?;
        if kind.trim().eq_ignore_ascii_case(&model) {
            if kind != model || matched.is_some() {
                return Err(Problem::Controller);
            }
            let serial = row["serialNumber"]
                .as_str()
                .ok_or(Problem::Controller)?
                .trim()
                .as_bytes();
            if !(4..=28).contains(&serial.len())
                || !serial.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
                || serial.iter().filter(|b| b.is_ascii_alphanumeric()).count() < 4
                || serial.iter().all(|b| *b == serial[0])
            {
                return Err(Problem::Controller);
            }
            matched = Some(Unit::new(unit.pid, serial, 0));
        }
    }
    matched.ok_or(Problem::Controller)
}
fn query(link: &mut impl Link, unit: Unit, name: &'static str) -> Result<Value> {
    let reply = link.exchange(json!({
        "name": name,
        "id": REQUEST_ID,
        "parameters": {"deviceType":format!("{:04X}", unit.pid)}
    }))?;
    // The provider receives unsolicited events on this channel too. Never
    // let an event or late reply act as a snapshot or a successful write.
    if reply.get("messageType").is_some_and(|m| m != "Response")
        || reply.get("id").is_some_and(|id| id != REQUEST_ID)
        || reply.get("failed").is_some_and(|f| f != false)
    {
        return Err(Problem::Unreadable);
    }
    reply.get("data").cloned().ok_or(Problem::Unreadable)
}

fn read(link: &mut impl Link, unit: Unit) -> Result<Profiles> {
    let identity = identity(&query(link, unit, "GetDeviceList")?, unit)?;
    let list = query(link, unit, "getProfileList")?;
    let entries = rows(&list)?;
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut profiles = Vec::with_capacity(entries.len());
    for row in entries {
        let (key, label) = profile(row)?;
        if !ids.insert(key.clone()) || !names.insert(label.to_lowercase()) {
            return Err(Problem::Unreadable);
        }
        profiles.push((label, key));
    }
    profiles.sort_unstable();
    let (selected, title) = profile(&query(link, unit, "getCurrentProfile")?)?;
    let current = profiles
        .iter()
        .position(|(label, key)| key == &selected && label == &title)
        .ok_or(Problem::Unreadable)?;
    let dynamic = query(link, unit, "getFollowMode")?["isEnabled"]
        .as_bool()
        .ok_or(Problem::Unreadable)?;
    let (labels, keys) = profiles.into_iter().unzip();
    Ok(Profiles {
        identity,
        keys,
        labels,
        current,
        dynamic,
    })
}

pub(super) fn run(
    link: &mut impl Link,
    unit: Unit,
    selection: Option<(&Review, usize)>,
) -> Result<Review> {
    let endpoint = link.endpoint();
    if let Some((review, index)) = selection
        && (review.unit != unit
            || review.endpoint != endpoint
            || review.expired()
            || review.dynamic()
            || index >= review.labels().len()
            || index == review.active())
    {
        return Err(Problem::Changed);
    }
    let mut profiles = read(link, unit)?;
    link.check()?;
    if let Some((review, index)) = selection {
        if profiles != review.profiles || review.expired() {
            return Err(Problem::Changed);
        }
        let key = &profiles.keys[index];
        // Always read back over a fresh, verified connection, including
        // after a lost acknowledgment. Never send a second setter.
        let _ = link.exchange(json!({
            "name":"setCurrentProfile",
            "id": REQUEST_ID,
            "parameters": {
                "deviceType": format!("{:04X}", unit.pid),
                "applicationName":key.app,
                "profileName":key.profile
            }
        }));
        profiles.current = index;
        let verified = link.reconnect().and_then(|()| {
            if endpoint != link.endpoint() {
                return Err(Problem::Changed);
            }
            let actual = read(link, unit)?;
            link.check()?;
            Ok(actual)
        });
        if verified.as_ref() != Ok(&profiles) {
            return Err(Problem::Unconfirmed);
        }
    }
    Ok(Review {
        unit,
        endpoint,
        profiles,
        at: Instant::now(),
    })
}
