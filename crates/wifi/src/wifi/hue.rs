//! Local Hue Bridge v2. The caller supplies a private IP and explicitly
//! pairs or recalls a saved key. Entertainment uses a separate, explicit
//! session on an existing area and never commandeers a busy bridge.
mod color;
#[cfg(windows)]
mod credentials;
mod entertainment;
use color::{Color, Temperature, Xy};
mod http;
pub use entertainment::{Area, Session};
pub fn discover() -> Result<Vec<Ipv4Addr>> {
    super::network::hue_bridges()
}
mod tls;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use std::{collections::BTreeSet, net::Ipv4Addr, sync::Arc, thread, time::Duration};
use tls::Identity;
use zeroize::Zeroizing;

const LIGHTS: &str = "/clip/v2/resource/light";

// Deliberately no Debug or Serialize. The token is shared with the worker
// only while this session is in use, and cleared on release of the last copy.
#[derive(Clone)]
pub struct Bridge {
    ip: Ipv4Addr,
    identity: Identity,
    key: Arc<Zeroizing<String>>,
    client: Option<Arc<Zeroizing<[u8; 16]>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Light {
    pub id: String,
    pub name: String,
    pub on: bool,
    pub brightness: Option<u8>,
    pub minimum: u8,
    level: Option<f64>,
    color: Option<Color>,
    temperature: Option<Temperature>,
    bridge: [u8; 32],
}

fn valid_key(key: &str) -> bool {
    (16..=128).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

struct Registration {
    username: Zeroizing<String>,
    client: Option<Zeroizing<[u8; 16]>>,
}
fn registration(bytes: &[u8]) -> Result<Registration> {
    #[derive(Deserialize)]
    struct Reply<'a> {
        #[serde(borrow)]
        success: Option<Created<'a>>,
        error: Option<Failure>,
    }
    #[derive(Deserialize)]
    struct Created<'a> {
        username: &'a str,
        #[serde(borrow)]
        clientkey: Option<&'a str>,
    }
    #[derive(Deserialize)]
    struct Failure {
        r#type: u32,
    }
    let [reply]: [Reply<'_>; 1] = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!("Invalid Hue pairing response"))?;
    match (reply.success, reply.error) {
        (
            Some(Created {
                username,
                clientkey,
            }),
            None,
        ) if valid_key(username) => {
            let client = clientkey
                .map(|raw| -> Result<_> {
                    ensure!(
                        raw.len() == 32 && raw.as_bytes().iter().all(u8::is_ascii_hexdigit),
                        "Invalid Hue streaming credential"
                    );
                    let mut value = Zeroizing::new([0; 16]);
                    for (i, v) in value.iter_mut().enumerate() {
                        *v = u8::from_str_radix(&raw[i * 2..i * 2 + 2], 16)?;
                    }
                    Ok(value)
                })
                .transpose()?;
            Ok(Registration {
                username: Zeroizing::new(username.to_owned()),
                client,
            })
        }
        (None, Some(Failure { r#type: 101 })) => {
            bail!("Press the Hue Bridge button and pair again within 30 seconds")
        }
        _ => bail!("Hue pairing was not confirmed"),
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[derive(Deserialize)]
struct Envelope<T> {
    errors: Vec<serde::de::IgnoredAny>,
    data: Vec<T>,
}

// A definite refusal must not be treated as a lost reply to Start.
#[derive(Debug)]
struct Refused(&'static str);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Refused {}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<Vec<T>> {
    let response: Envelope<T> = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!("Invalid Hue resource response"))?;
    if !response.errors.is_empty() && response.data.is_empty() {
        bail!(Refused("Hue reported a resource error"));
    }
    ensure!(response.errors.is_empty(), "Hue reported a resource error");
    Ok(response.data)
}

#[derive(Deserialize)]
struct Resource {
    id: String,
    r#type: String,
    metadata: Metadata,
    on: Power,
    dimming: Option<Dimming>,
    color: Option<Color>,
    color_temperature: Option<Temperature>,
}
#[derive(Deserialize)]
struct Metadata {
    name: String,
}
#[derive(Deserialize)]
struct Power {
    on: bool,
}
#[derive(Deserialize)]
struct Dimming {
    brightness: f64,
    min_dim_level: Option<f64>,
}

impl Resource {
    fn light(self, bridge: [u8; 32]) -> Result<Light> {
        ensure!(
            self.r#type == "light" && valid_id(&self.id),
            "Invalid Hue light ID"
        );
        let mut minimum = 1;
        let mut level = None;
        if let Some(dimming) = self.dimming {
            let min = dimming.min_dim_level.unwrap_or(1.);
            ensure!(
                (0.0..=100.).contains(&dimming.brightness) && (0.0..=100.).contains(&min),
                "Invalid Hue brightness"
            );
            minimum = (min.ceil() as u8).max(1);
            level = Some(dimming.brightness);
        }
        let name: String = self
            .metadata
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect();
        Ok(Light {
            id: self.id,
            name,
            on: self.on.on,
            brightness: level.map(|v| v.round() as u8),
            minimum,
            color: self.color,
            temperature: self.color_temperature,
            level,
            bridge,
        })
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Power(bool),
    Brightness(u8),
    Temperature(u16),
    Color(Xy),
}
impl Edit {
    fn body(self, light: &Light) -> Result<String> {
        Ok(match self {
            Self::Power(on) if on != light.on => format!(r#"{{"on":{{"on":{on}}}}}"#),
            Self::Brightness(n)
                if light.on
                    && light.brightness.is_some_and(|old| old != n)
                    && (light.minimum..=100).contains(&n) =>
            {
                format!(r#"{{"dimming":{{"brightness":{n}}}}}"#)
            }
            Self::Temperature(n)
                if light.on
                    && light
                        .temperature
                        .is_some_and(|t| t.current() != Some(n) && t.within(n)) =>
            {
                format!(r#"{{"color_temperature":{{"mirek":{n}}}}}"#)
            }
            Self::Color(p)
                if light.on && light.xy_changed(p) && light.color.is_some_and(|c| c.accepts(p)) =>
            {
                serde_json::json!({"color":{"xy":{"x":p.x,"y":p.y}}}).to_string()
            }
            _ => bail!("Invalid or unchanged Hue setting"),
        })
    }
    fn confirmed(self, before: &Light, light: &Light) -> bool {
        match self {
            Self::Power(on) => light.on == on,
            Self::Brightness(n) => light.on && light.brightness == Some(n),
            Self::Temperature(n) => {
                let previous = before.temperature.and_then(Temperature::current);
                light.on
                    && light
                        .temperature
                        .and_then(Temperature::current)
                        .is_some_and(|v| Some(v) != previous && v.abs_diff(n) <= 1)
            }
            Self::Color(p) => light.on && light.confirms_color(before, p),
        }
    }
}

impl Bridge {
    pub fn ip(&self) -> Ipv4Addr {
        self.ip
    }
    pub fn id(&self) -> &str {
        &self.identity.id
    }

    pub fn pair(ip: Ipv4Addr) -> Result<Self> {
        let (mut stream, identity) = tls::connect(ip, None)?;
        let bytes = http::exchange(
            &mut stream,
            ip,
            None,
            "/api",
            Some(r#"{"devicetype":"UnSynapsed#desktop","generateclientkey":true}"#),
        )?;
        let keys = registration(&bytes)?;
        let bridge = Self {
            ip,
            identity,
            key: Arc::new(keys.username),
            client: keys.client.map(Arc::new),
        };
        drop(bytes);
        drop(stream);
        bridge.check_identity()?;
        Ok(bridge)
    }

    fn request<T: DeserializeOwned>(&self, path: &str, body: Option<&str>) -> Result<Vec<T>> {
        let (mut stream, _) = tls::connect(self.ip, Some(&self.identity))?;
        let bytes = http::exchange(&mut stream, self.ip, Some(&self.key), path, body)?;
        decode(&bytes)
    }

    fn check_identity(&self) -> Result<()> {
        #[derive(Deserialize)]
        struct Info {
            r#type: String,
            bridge_id: String,
        }
        let bridges: Vec<Info> = self.request("/clip/v2/resource/bridge", None)?;
        ensure!(
            matches!(bridges.as_slice(), [info] if info.r#type == "bridge" && info.bridge_id.eq_ignore_ascii_case(self.id())),
            "Hue Bridge identity does not match its certificate"
        );
        Ok(())
    }

    pub fn lights(&self) -> Result<Vec<Light>> {
        let mut ids = BTreeSet::new();
        let mut lights = Vec::new();
        for resource in self.request::<Resource>(LIGHTS, None)? {
            ensure!(
                ids.insert(resource.id.to_ascii_lowercase()),
                "Duplicate Hue light ID"
            );
            lights.push(resource.light(self.identity.fingerprint)?);
        }
        Ok(lights)
    }

    fn read_one(&self, id: &str) -> Result<Light> {
        ensure!(valid_id(id), "Invalid Hue light ID");
        let mut resources = self.request::<Resource>(&format!("{LIGHTS}/{id}"), None)?;
        ensure!(
            resources.len() == 1 && resources[0].id == id,
            "Hue light changed"
        );
        resources.remove(0).light(self.identity.fingerprint)
    }

    pub fn set_power(&self, light: &Light, on: bool) -> Result<Light> {
        self.apply(light, Edit::Power(on))
    }
    pub fn set_brightness(&self, light: &Light, percent: u8) -> Result<Light> {
        self.apply(light, Edit::Brightness(percent))
    }

    fn apply(&self, light: &Light, edit: Edit) -> Result<Light> {
        ensure!(
            light.bridge == self.identity.fingerprint && valid_id(&light.id),
            "Select a light on this bridge"
        );
        change(
            light,
            edit,
            || self.read_one(&light.id),
            |body| self.request(&format!("{LIGHTS}/{}", light.id), Some(body)),
        )
    }
}

#[derive(Deserialize)]
struct Changed {
    rid: String,
    rtype: String,
}

fn change(
    light: &Light,
    edit: Edit,
    mut read: impl FnMut() -> Result<Light>,
    write: impl FnOnce(&str) -> Result<Vec<Changed>>,
) -> Result<Light> {
    let body = edit.body(light)?;
    ensure!(
        read()? == *light,
        "Hue light changed. Refresh before applying"
    );
    let reply = write(&body).context("Hue write could not be confirmed. Refresh")?;
    ensure!(
        matches!(reply.as_slice(), [item] if item.rtype == "light" && item.rid == light.id),
        "Unexpected Hue write response. Refresh"
    );
    // An early read during a fade can still be the old value, even within
    // the rounding tolerance. Retry only reads, never the write.
    for delay in [100, 250, 450] {
        thread::sleep(Duration::from_millis(delay));
        let current = read().context("Hue light may have changed. Refresh")?;
        if edit.confirmed(light, &current) {
            return Ok(current);
        }
    }
    bail!("Hue Bridge did not confirm the new value. Refresh")
}

#[cfg(test)]
mod tests;
