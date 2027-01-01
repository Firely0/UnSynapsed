//! Reviewed, write-only matrix output. Only a single Studio picture or
//! the manually started Fire preset can use these rows. Never give them
//! to games, imported players, linked profiles, reconnect or wake rules.
//!
//! Razer DeviceManifest LED MatrixPos → DevicePos, rzDevice25LedMatrix
//! and rzDevice25Legacy setChromaFrameLightingEngine, SDK 2.5 class 03.
//! Compare OpenRazer matrix_custom_frame and matrix_effect_custom in
//! razerkbd_driver.c, razermouse_driver.c and razeraccessory_driver.c.
//! Use the manifest's linear bar transport on the two Nagas. The separate
//! 03/0D stored effect and the driver's 0F/03 alternative are never used.
pub mod fire;
use super::*;
use crate::{
    catalog::{
        WriteEvidence, scenes,
        units::{self, Unit},
    },
    studio::{Kind, Output, Rgb, Timeline, layout},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

#[derive(Clone, Copy)]
enum Route {
    Keys(u8),
    Bar(u8, u8),
    // A single visual cell spans this whole Blade keyboard. Use the
    // existing reviewed Static command without entering custom mode.
    Solid,
}

fn route(pid: u16) -> Option<Route> {
    Some(match pid {
        0x0203 | 0x0209 | 0x0211 | 0x0216 => Route::Keys(0xff),
        0x0221 => Route::Keys(0x3f),
        0x0046 => Route::Bar(0xff, 16),
        0x0050 | 0x0053 => Route::Bar(0x3f, 3),
        0x0c00 => Route::Bar(0xff, 15),
        0x0239 => Route::Solid,
        _ => return None,
    })
}

pub fn supported(pid: u16) -> bool {
    route(pid).is_some()
}

#[derive(Clone)]
struct Map {
    // Exact hardware editions with identical wiring for this layout.
    editions: BTreeSet<u8>,
    order: Vec<Option<u16>>,
}

static MAPS: LazyLock<BTreeMap<(u16, u8), Map>> = LazyLock::new(|| {
    let mut maps = BTreeMap::new();
    let file = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../devices/led-stills.tsv"
    ));
    for line in file
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let mut fields = line.split('\t');
        let labels = fields.next().unwrap();
        let rows: usize = fields.next().unwrap().parse().unwrap();
        let cols: usize = fields.next().unwrap().parse().unwrap();
        let order: Vec<_> = fields
            .next()
            .unwrap()
            .split_ascii_whitespace()
            .map(|v| (v != "-").then(|| u16::from_str_radix(v, 16).unwrap()))
            .collect();
        assert!(fields.next().is_none() && order.len() == rows * cols);
        let ids: BTreeSet<_> = order.iter().flatten().copied().collect();
        assert_eq!(ids.len(), order.iter().flatten().count());
        for label in labels.split(',') {
            let (pid, layout) = label.split_once('.').unwrap();
            let (id, edition) = layout.split_once('.').unwrap();
            let pid = u16::from_str_radix(pid, 16).unwrap();
            let id = id.parse().unwrap();
            let edition: u8 = edition.parse().unwrap();
            let expected = match route(pid).unwrap() {
                Route::Keys(_) => (6, 22),
                Route::Bar(_, n) => (1, n as usize),
                Route::Solid => unreachable!(),
            };
            assert_eq!(expected, (rows, cols));
            let layout = layout::design::find(pid, id).unwrap();
            assert!(layout.preview_only() && layout.all() == ids);
            let map = maps.entry((pid, id)).or_insert_with(|| Map {
                editions: BTreeSet::new(),
                order: order.clone(),
            });
            assert_eq!(map.order, order);
            assert!(map.editions.insert(edition));
        }
    }
    maps
});

/// A single time sample of explicit, per-cell layers. Neither a global
/// fallback nor a layer that depends on private live data can enroll a unit.
pub struct Still {
    picture: Frame,
    pub(in crate::catalog::quick_lighting) approved: bool,
}

struct Frame {
    unit: Unit,
    id: u8,
    edition: Option<u8>,
    before: Vec<(Control, Value)>,
    cells: BTreeMap<u16, Rgb>,
}

impl Still {
    pub fn layout(pid: u16, scene: &Timeline) -> Option<u8> {
        route(pid)?;
        let target = Output::Product(pid);
        let timeline = scene.selected(target);
        let id = timeline.matrix_layout()?;
        let layout = layout::design::find(pid, id)?;
        if !layout.preview_only()
            || timeline.reactive()
            || timeline.layers.iter().filter(|l| l.enabled()).any(|l| {
                l.has_screen_data()
                    || matches!(l.kind, Kind::Audio | Kind::Battery | Kind::Reactive)
                    || !l.mask.is_empty()
            })
            || !timeline
                .layers
                .iter()
                .any(|l| l.enabled() && l.target == Some(target) && l.pixels.is_some())
        {
            return None;
        }
        match route(pid)? {
            Route::Solid => (layout.visible().count() == 1).then_some(id),
            _ => MAPS.contains_key(&(pid, id)).then_some(id),
        }
    }

    pub fn render(
        unit: Unit,
        actual: &[(Control, Value)],
        scene: &Timeline,
        ms: u32,
    ) -> Result<Self> {
        let pid = unit.pid;
        ensure!(
            !unit.bluetooth && ms < scene.length,
            "Wrong lighting connection"
        );
        scene.validate()?;
        let id =
            Self::layout(pid, scene).context("Check the lighting layout and live frame support")?;
        let before = levels(pid, actual)?;
        let mut picture = Frame::new(unit, id, before);
        picture.render(&scene.selected(Output::Product(pid)), ms)?;
        Ok(Self {
            picture,
            approved: false,
        })
    }

    pub fn preview(&self) -> impl Iterator<Item = ([u16; 4], Rgb)> + '_ {
        layout::design::find(self.picture.unit.pid, self.picture.id)
            .unwrap()
            .visible()
            .map(|cell| (cell.bounds, self.picture.cells[&cell.id]))
    }

    pub fn review(self) -> super::super::Plan {
        super::super::Plan::temporary(
            self.picture.unit.pid,
            super::super::WriteOnly::Picture(Box::new(self)),
        )
    }

    pub(in crate::catalog::quick_lighting) fn confirmation(&self) -> String {
        "\nStill picture from Studio\n\nThis replaces the device lighting. The previous effect cannot be read or restored automatically. Close other RGB apps first.\n\nSend this frame once. Check the lights on the device. Apply a Quick Effect to change them again.".into()
    }

    pub(in crate::catalog::quick_lighting) fn apply(
        &self,
        link: &mut Link,
        actual: &[(Control, Value)],
        evidence: &mut Option<WriteEvidence>,
    ) -> Result<()> {
        self.picture.available(link)?;
        ensure!(
            guard(link.pid, actual).as_ref() == Some(&self.picture.before),
            "Lighting changed since the last read"
        );
        self.picture.send(link, evidence)
    }
}

fn levels(pid: u16, actual: &[(Control, Value)]) -> Result<Vec<(Control, Value)>> {
    let before = guard(pid, actual).context("Read controls first")?;
    ensure!(
        before
            .iter()
            .all(|(_, v)| matches!(v, Value::Brightness(1..))),
        "All lighting zones are off"
    );
    Ok(before)
}

fn keyboard_layout(link: &mut Link, tx: u8) -> Result<(u8, u8)> {
    let raw = link.request(tx, 0, 0x86, 3, &[])?;
    let &[layout, edition, _] = raw.as_slice() else {
        bail!("Lighting layout changed");
    };
    let id = layout & 0x7f;
    ensure!(
        MAPS.get(&(link.pid, id))
            .is_some_and(|m| m.editions.contains(&edition)),
        "Lighting layout changed"
    );
    Ok((id, edition))
}

impl Frame {
    fn new(unit: Unit, id: u8, before: Vec<(Control, Value)>) -> Self {
        Self {
            unit,
            id,
            before,
            edition: None,
            cells: BTreeMap::new(),
        }
    }

    fn render(&mut self, timeline: &Timeline, ms: u32) -> Result<()> {
        let layout =
            layout::design::find(self.unit.pid, self.id).context("Missing lighting layout")?;
        for cell in layout.visible() {
            let rgb = timeline.pixel(ms, cell.region, layout, cell, 0.)?;
            let color = rgb.map(|c| ((c as u16 * timeline.level as u16 + 50) / 100) as u8);
            self.cells.insert(cell.id, color);
        }
        Ok(())
    }

    fn available(&self, link: &Link) -> Result<()> {
        scenes::require_device_management(link.pid)?;
        ensure!(
            link.pid == self.unit.pid
                && link.io.paired_receiver().is_none()
                && scenes::lighting_arrival(link.pid) == Some(self.unit)
                && units::selected().is_none_or(|u| u == self.unit)
                && scenes::same_arrival(link.pid, Some(self.unit)),
            "Lighting connection changed"
        );
        Ok(())
    }

    fn check(&self, link: &mut Link, route: Route) -> Result<()> {
        self.available(link)?;
        if let Route::Keys(tx) = route {
            let (layout, edition) = keyboard_layout(link, tx)?;
            ensure!(
                layout == self.id && self.edition.is_none_or(|e| e == edition),
                "Lighting layout changed"
            );
        }
        for &(control, old) in &self.before {
            ensure!(
                control.read(link)? == old,
                "Lighting changed since the last read"
            );
        }
        self.available(link)
    }

    fn send(&self, link: &mut Link, evidence: &mut Option<WriteEvidence>) -> Result<()> {
        let pid = link.pid;
        let route = route(pid).context("Wrong lighting connection")?;
        self.check(link, route)?;
        if let Route::Solid = route {
            let (tx, _, mask) = endpoint(pid).context("Wrong lighting connection")?;
            let rgb = *self
                .cells
                .values()
                .next()
                .context("Missing lighting layout")?;
            let data = encode(mask, Value::Effect(1, rgb))?;
            *evidence = None;
            link.request(tx, 3, 10, data.len() as u8, &data)?;
            return Ok(());
        }
        let map = &MAPS[&(pid, self.id)];
        let (tx, op, cols) = match route {
            Route::Keys(tx) => (tx, 11, 22),
            Route::Bar(tx, cols) => (tx, 12, cols),
            Route::Solid => unreachable!(),
        };
        for (row, ids) in map.order.chunks_exact(cols as usize).enumerate() {
            let mut row_data = [0; 4 + 3 * 22];
            let header = if op == 11 { 4 } else { 2 };
            let data = &mut row_data[..header + 3 * ids.len()];
            if op == 11 {
                data[0..2].copy_from_slice(&[0xff, row as u8]);
            }
            data[header - 1] = cols - 1;
            for (out, id) in data[header..].chunks_exact_mut(3).zip(ids) {
                if let Some(id) = id {
                    out.copy_from_slice(self.cells.get(id).context("Missing lighting layout")?);
                }
            }
            self.available(link)?;
            *evidence = None;
            link.request(tx, 3, op, data.len() as u8, data)?;
        }
        // Preserve partial-failure uncertainty. No activation on a lost
        // row, changed layout or level. No retry, guessed state or rollback.
        self.check(link, route)?;
        link.request(tx, 3, 10, 2, &[5, 0])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
