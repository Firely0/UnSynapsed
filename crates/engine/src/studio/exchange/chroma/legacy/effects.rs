//! Synapse 3 writes defaults for unrelated effects too (e.g. Speed=5 on
//! Static). Only interpret fields the Studio converter uses for this kind.
use super::*;

pub(super) const ALPHA: &str = "Studio approximates transparent color stops with Screen blending.";
const DURATIONS: &str = "Review short and long effect durations after conversion.";

pub(super) fn apply(l: &mut Layer, r: Xml<'_>, notes: &mut Notes) -> Result<()> {
    if l.kind == Kind::Reactive && field(r, "RandomColor")?.unwrap_or(false) {
        // A random fade can have two blank RzColor placeholders.
        l.motion.random_color = true;
    } else {
        colors(l, r, notes)?;
    }
    if l.kind.speed().is_some() {
        l.motion.speed = Some(field(r, "Speed")?.context(BAD_REGION)?);
        if l.kind != Kind::Wheel {
            l.motion.width = field(r, "Width")?.unwrap_or(100);
            notes.insert("Travel speed uses the local canvas scale.".into());
        }
    }
    if l.kind.speed().is_some() || l.kind == Kind::Breathing {
        let start = match text(r, "Start")? {
            Some("onkeypress") => Some("onPress"),
            Some("onselectedkeypress") => Some("onSelectedKeys"),
            Some("onkeyrelease") => Some("onRelease"),
            Some("onselectedkeyrelease") => Some("onSelectedKeysRelease"),
            other => other,
        };
        let end = match text(r, "End")? {
            Some("Never") => Some("never"),
            Some("after 1 cycle") => Some("after"),
            Some("Toggle") => Some("toggle"),
            Some("onkeyrelease") => Some("onRelease"),
            other => other,
        };
        playback(l, start, end, notes)?;
        if end == Some("after") {
            l.motion.cycles = field(r, "Cycle")?.unwrap_or(1);
            ensure!(
                (1..=100).contains(&l.motion.cycles),
                "Invalid repeat count."
            );
        }
    }
    match l.kind {
        Kind::Wave => {
            let seconds = field::<f64>(r, "Pause")?.unwrap_or(0.);
            ensure!((0.0..=60.).contains(&seconds), BAD_REGION);
            l.motion.pause = (seconds * 1000.).round() as u32;
            l.motion.split = field(r, "Split")?.unwrap_or(false);
            l.angle = field::<u16>(r, "Angle")?.unwrap_or(0) % 360;
        }
        Kind::Audio => {
            let boost = field::<f64>(r, "BoostLevel")?.unwrap_or(1.);
            ensure!(boost.is_finite() && boost >= 0., BAD_REGION);
            l.motion.set_audio_gain(audio_gain(boost));
            notes.insert("Audio Meter uses local playback levels and fixed decay.".into());
        }
        Kind::Reactive | Kind::Spectrum | Kind::Breathing | Kind::Starlight => {
            let periods = match l.kind {
                Kind::Reactive => [2000, 1500, 500],
                Kind::Spectrum => [75480, 37740, 18870],
                Kind::Breathing => [28000, 14000, 6000],
                Kind::Starlight => [3000, 1700, 500],
                _ => unreachable!(),
            };
            // Studio's migration indexes the descending preset tables by
            // short, medium, long in that order, including for Reactive.
            let index = match text(r, "Duration")? {
                Some("short") => 0,
                Some("medium") | None => 1,
                Some("long") => 2,
                _ => bail!(BAD_REGION),
            };
            if index != 1 {
                notes.insert(DURATIONS.into());
            }
            l.motion.period = Some(periods[index]);
            if l.kind == Kind::Starlight {
                l.motion.density = field(r, "Density")?.unwrap_or(1);
            }
            if l.kind != Kind::Reactive && field(r, "RandomColor")?.unwrap_or(false) {
                notes.insert("Random colors use the stored colors.".into());
            }
        }
        _ => {}
    }
    l.motion.validate(l.kind)
}

// Missing color channels default to zero in RzColor, including an empty
// element for opaque black. Blank markers and zero alpha are transparent.
fn color(node: Xml<'_>) -> Result<(Rgb, u8)> {
    ensure!(
        node.children().all(|c| {
            if c.is_element() {
                matches!(
                    c.tag_name().name(),
                    "Red" | "Green" | "Blue" | "IsBlank" | "Alpha"
                )
            } else {
                !c.is_text() || c.text().is_none_or(|s| s.trim().is_empty())
            }
        }),
        "Check the RGB color."
    );
    let channels = ["Red", "Green", "Blue"];
    let mut rgb = [0; 3];
    for (v, name) in rgb.iter_mut().zip(channels) {
        *v = field(node, name)?.unwrap_or(0);
    }
    let alpha = if field(node, "IsBlank")?.unwrap_or(false) {
        0
    } else {
        field(node, "Alpha")?.unwrap_or(255)
    };
    Ok((rgb, alpha))
}

fn colors(l: &mut Layer, region: Xml<'_>, notes: &mut Notes) -> Result<()> {
    let colors = list(one(region, "Colors")?, "RzColor", 64)?
        .into_iter()
        .map(color)
        .collect::<Result<Vec<_>>>()?;
    let &(first, opacity) = colors.first().context("Check the RGB color.")?;
    if matches!(l.kind, Kind::Static | Kind::Reactive) {
        ensure!(colors.len() <= 2, "Check the RGB color.");
        l.opacity = scaled(l.opacity, opacity);
        l.stops = [(0, first), (1000, first)].into();
        return Ok(());
    }
    let uniform = colors.iter().all(|c| c.1 == opacity);
    if uniform {
        l.opacity = scaled(l.opacity, opacity);
    } else {
        // Black in a Screen layer keeps the underlying color visible.
        // This is an approximation for gradients over colored layers.
        l.blend = Blend::Screen;
        notes.insert(ALPHA.into());
    }
    let rendered = |(rgb, alpha): (Rgb, u8)| {
        if uniform {
            rgb
        } else {
            rgb.map(|channel| scaled(channel, alpha))
        }
    };
    if matches!(l.kind, Kind::Fire | Kind::Breathing) {
        ensure!(colors.len() <= 2, "Check the RGB color.");
        let a = rendered(colors[0]);
        let b = colors.get(1).copied().map_or(a, rendered);
        l.stops = [(0, a), (500, b), (1000, a)].into();
        return Ok(());
    }
    let times = list(one(region, "Stops")?, "unsignedInt", 64)?;
    ensure!(times.len() == colors.len(), "Invalid color stops");
    let mut stops = Vec::with_capacity(times.len() + 1);
    for (time, color) in times.into_iter().zip(colors) {
        let offset = scalar(time)?
            .parse::<u16>()
            .ok()
            .context("Invalid color stop.")?;
        stops.push(Ok((offset, rendered(color))));
    }
    if stops.len() == 1 {
        // The Synapse converter adds a black endpoint to single-stop ramps.
        stops.push(Ok((100, [0; 3])));
    }
    palette(l, stops.into_iter(), notes)?;
    ensure!(l.stops.len() <= 64, "Too many color stops.");
    Ok(())
}

fn scaled(value: u8, alpha: u8) -> u8 {
    ((u16::from(value) * u16::from(alpha) + 127) / 255) as u8
}
