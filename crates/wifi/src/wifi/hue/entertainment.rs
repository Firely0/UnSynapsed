//! Entertainment v2 uses the bridge's configured channel IDs and geometry.
//! Recheck the selected area immediately before starting, then verify our
//! own application ID on every ownership check, including before stopping.
mod stream;
use super::{Bridge, Changed, Metadata, http, tls, valid_id};
use crate::studio::{
    Timeline,
    layout::{Cell, Layout},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    io::{Read, Write},
};
pub use stream::Session;

const AREAS: &str = "/clip/v2/resource/entertainment_configuration";
const TYPE: &str = "entertainment_configuration";

#[derive(Deserialize)]
struct Resource {
    id: String,
    r#type: String,
    metadata: Metadata,
    status: String,
    active_streamer: Option<Changed>,
    channels: Vec<Channel>,
}
#[derive(Deserialize)]
struct Channel {
    channel_id: u8,
    position: Position,
}
#[derive(Deserialize)]
struct Position {
    x: f32,
    y: f32,
    #[serde(default)]
    z: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Area {
    pub name: String,
    pub id: String,
    pub points: Vec<(u8, [u16; 2])>,
    pub busy: bool,
    owner: Option<String>,
    bridge: [u8; 32],
}

fn area(r: Resource, bridge: [u8; 32]) -> Result<Area> {
    ensure!(
        r.r#type == TYPE && valid_id(&r.id) && matches!(r.status.as_str(), "active" | "inactive"),
        "Invalid Hue Entertainment Area"
    );
    let owner = r
        .active_streamer
        .map(|who| -> Result<_> {
            ensure!(
                who.rtype == "auth_v1" && valid_id(&who.rid),
                "Unknown Hue stream owner"
            );
            Ok(who.rid)
        })
        .transpose()?;
    let mut ids = BTreeSet::new();
    ensure!(r.channels.len() <= 128, "Too many Hue channels");
    let mut points = Vec::with_capacity(r.channels.len());
    for c in r.channels {
        ensure!(ids.insert(c.channel_id), "Duplicate Hue channel");
        let Position { x, y, z } = c.position;
        ensure!(
            [x, y, z]
                .into_iter()
                .all(|v| v.is_finite() && (-1.0..=1.0).contains(&v)),
            "Invalid Hue channel position"
        );
        points.push((
            c.channel_id,
            [
                ((x + 1.) * 2048.).round() as u16,
                ((1. - y) * 2048.).round() as u16,
            ],
        ));
    }
    points.sort_by_key(|p| p.0);
    Ok(Area {
        id: r.id,
        name: r
            .metadata
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect(),
        busy: r.status == "active" || owner.is_some(),
        owner,
        points,
        bridge,
    })
}

impl Area {
    pub fn supports(t: &Timeline) -> bool {
        crate::wifi::scenes::compatible(t)
    }
    fn same_layout(&self, other: &Self) -> bool {
        self.id == other.id && self.points == other.points && self.bridge == other.bridge
    }
    fn available(&self, fresh: &Self) -> Result<()> {
        ensure!(
            !self.points.is_empty() && self.same_layout(fresh),
            "The Hue area has changed. Refresh the list."
        );
        ensure!(
            !self.busy && !fresh.busy,
            "Stream busy. Stop the other controller first."
        );
        Ok(())
    }
    fn owns(&self, app: &str) -> bool {
        self.busy
            && self
                .owner
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(app))
    }
    fn confirm_action(&self, mut stream: impl Read + Write) -> Result<()> {
        let changes = super::decode::<Changed>(&http::finish(&mut stream)?)?;
        ensure!(
            matches!(changes.as_slice(),[a] if a.rid==self.id && a.rtype==TYPE),
            "Hue did not confirm the selected area"
        );
        Ok(())
    }
    fn release(
        &self,
        fresh: &Self,
        app: &str,
        start_confirmed: bool,
        stop: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if !fresh.busy {
            return Ok(());
        }
        ensure!(
            fresh.owns(app),
            "Another controller owns this area. Its stream was left alone."
        );
        // When Start itself was uncertain, the preflight is our only
        // evidence of the selected area. Do not stop a replacement layout.
        ensure!(
            start_confirmed || self.same_layout(fresh),
            "The Hue area has changed. Refresh the list."
        );
        stop().context("The Hue Bridge did not confirm Stop")
    }
    fn layout(&self) -> Layout {
        Layout {
            frames: true,
            key_span: None,
            horizontal_key_span: None,
            rows: 1,
            cols: self.points.len() as u8,
            size: [4096, 4096],
            outline: 0,
            design_size: 4096,
            cells: self
                .points
                .iter()
                .map(|&(id, [x, y])| Cell {
                    id: id.into(),
                    region: 0,
                    key: None,
                    groups: 0,
                    bounds: [x, y, 16, 16],
                    leds: vec![],
                })
                .collect(),
        }
    }
}

impl Bridge {
    pub fn can_stream(&self) -> bool {
        self.client.is_some()
    }
    pub fn areas(&self) -> Result<Vec<Area>> {
        let mut ids = BTreeSet::new();
        let mut result = vec![];
        for r in self.request::<Resource>(AREAS, None)? {
            ensure!(
                ids.insert(r.id.to_ascii_lowercase()) && ids.len() <= 128,
                "Unexpected Hue area list"
            );
            result.push(area(r, self.identity.fingerprint)?);
        }
        result.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(result)
    }
    fn current(&self, selected: &Area) -> Result<Area> {
        ensure!(
            selected.bridge == self.identity.fingerprint && valid_id(&selected.id),
            "Choose an area on this bridge"
        );
        let mut list = self.request::<Resource>(&format!("{AREAS}/{}", selected.id), None)?;
        ensure!(
            list.len() == 1 && list[0].id == selected.id,
            "The selected Hue area is missing"
        );
        area(list.remove(0), self.identity.fingerprint)
    }
    fn application(&self) -> Result<String> {
        let (mut stream, _) = tls::connect(self.ip, Some(&self.identity))?;
        http::application(&mut stream, self.ip, &self.key)
    }
    fn submit_action(&self, selected: &Area, start: bool) -> Result<impl Read + Write> {
        ensure!(
            selected.bridge == self.identity.fingerprint && valid_id(&selected.id),
            "Wrong Hue bridge"
        );
        let body = if start {
            r#"{"action":"start"}"#
        } else {
            r#"{"action":"stop"}"#
        };
        let (mut stream, _) = tls::connect(self.ip, Some(&self.identity))?;
        http::submit(
            &mut stream,
            self.ip,
            Some(&self.key),
            &format!("{AREAS}/{}", selected.id),
            Some(body),
        )?;
        Ok(stream)
    }
}
