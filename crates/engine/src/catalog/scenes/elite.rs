//! DeathAdder Elite exposes an independently restorable preset on each
//! light. The two host samples are never sent to a matrix command.
use super::*;
use crate::studio::layout;
use elite_lighting::{PID, Playback};

pub(super) fn prepare(
    link: &mut Link,
    routes: &radio::Routes,
    prior: Option<&Playback>,
) -> Result<(Panel, Box<Playback>)> {
    ensure!(
        link.pid == PID && !routes.contains_key(&PID) && link.io.paired_receiver().is_none(),
        "Lighting connection changed"
    );
    let mut playback = if let Some(old) = prior {
        old.takeover(link)?
    } else {
        Playback::studio(link)?
    };
    playback.resume_studio();
    let mut zones = BTreeMap::new();
    for control in playback.controls() {
        let Control::Effect { tx, zone, mask } = control else {
            bail!("Unknown lighting zone");
        };
        zones.insert(zone, Region::new(tx, zone, mask));
    }
    let panel = Panel {
        pid: PID,
        receiver: None,
        slot: None,
        zones,
        map: Some(matrix::Map {
            id: 0,
            frames: Ok(matrix::Coverage::Full),
            ports: None,
        }),
        wiring: None,
    };
    Ok((panel, Box::new(playback)))
}

pub(super) fn supported(program: &Program) -> bool {
    let Program::Layers(t) = program else {
        return false; // Presets are first converted by Panel::room_layer.
    };
    !t.local_reactive()
        && t.layers.iter().all(|l| {
            l.target.is_none_or(|out| out == Output::Product(PID))
                && l.mask.iter().all(|id| matches!(id, 1 | 4))
        })
}

pub(super) fn show(
    playback: &mut Playback,
    link: &mut Link,
    program: &Program,
    elapsed: Duration,
    peak: impl Into<crate::meter::Signal> + Copy,
) -> Result<()> {
    let Program::Layers(t) = program else {
        bail!("Use a supported pixel effect");
    };
    let map = layout::find(PID, 0).context("Missing lighting layout")?;
    let mut colors = [None; 2];
    for (index, zone) in [1, 4].into_iter().enumerate() {
        let cell = map
            .visible()
            .find(|c| c.region == zone)
            .context("Unknown lighting zone")?;
        if t.layers.iter().any(|l| {
            l.contains(zone) && l.pixels.as_ref().is_none_or(|s| s.cells.contains(&cell.id))
        }) {
            // pixel already applies the timeline's level, including
            // Ambient. A separate dimmer owns live hardware brightness.
            colors[index] = Some(pixel(program, elapsed, peak, map, cell)?);
        }
    }
    playback.present(link, colors, Instant::now())
}
