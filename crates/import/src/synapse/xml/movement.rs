//! Synapse XML uses screen pixels and milliseconds. The engine uses normalized
//! coordinates for screen/window movement and logical pixels for cursor offsets.
use super::{Node, Step, child, text};
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Copy)]
pub(in crate::synapse) struct Canvas {
    pub screen: Option<[i32; 2]>,
    pub scale: f64,
}
impl Canvas {
    pub fn local() -> Self {
        #[cfg(windows)]
        // SAFETY: the calls take no pointers and return the primary display metrics.
        let (screen, scale) = unsafe {
            use windows_sys::Win32::UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*};
            let dpi = GetDpiForSystem();
            (
                Some([GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)]),
                if dpi == 0 { 1. } else { f64::from(dpi) / 96. },
            )
        };
        #[cfg(not(windows))]
        let (screen, scale) = {
            #[cfg(target_os = "linux")]
            if unsynapsed_base::foreground::LINUX_SESSION.wayland {
                // Importing a file must never request a focused window or cursor sample.
                return Self {
                    screen: crate::catalog::system::screen::wayland_canvas(),
                    scale: 1.,
                };
            }
            (crate::pointer::screen_size(), 1.)
        };
        Self { screen, scale }
    }
    fn dimensions(self) -> Result<[f64; 2]> {
        self.screen
            .filter(|size| size.iter().all(|&n| n > 0))
            .map(|size| size.map(f64::from))
            .context("A primary display is required for screen or window movement. Use JSON to keep the normalized coordinates.")
    }
    pub fn pixels(self, x: u16, y: u16) -> Result<[f64; 2]> {
        let [w, h] = self.dimensions()?;
        Ok([f64::from(x) * w / 65535., f64::from(y) * h / 65535.])
    }
    pub(in crate::synapse) fn decode(self, mode: u8, x: f64, y: f64) -> Result<Step> {
        // JS Math.round breaks negative ties toward positive infinity.
        let round = |n: f64| (n + 0.5).floor();
        if mode == 3 {
            let logical = |p: f64| -> Result<i32> {
                let p = round(p / self.scale);
                ensure!(
                    (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&p),
                    "Invalid movement offset"
                );
                Ok(p as i32)
            };
            return Ok(Step::Offset(logical(x)?, logical(y)?));
        }
        let [w, h] = self.dimensions()?;
        let axis = |p: f64, size: f64| -> Result<u16> {
            ensure!(
                (0.0..=size).contains(&p),
                "Pointer position is outside the primary display"
            );
            Ok(round(p / size * 65535.) as u16)
        };
        let (x, y) = (axis(x, w)?, axis(y, h)?);
        Ok(if mode == 1 {
            Step::Cursor(x, y)
        } else {
            Step::Foreground(x, y)
        })
    }
}

pub(super) fn mode(root: Node<'_, '_>, list: Node<'_, '_>) -> Result<u8> {
    let setting = list
        .children()
        .find(|n| n.has_tag_name("MacroEvent") && text(*n, "Type") == Some("actionBar"))
        .and_then(|bar| text(bar, "mmtSetting"));
    let from_header = match setting {
        Some("1") => Some(1),
        Some("2") => Some(2),
        Some("3") => Some(3),
        None | Some("0") => None,
        _ => bail!("Unknown pointer tracking setting"),
    };
    let from_root = match child(root, "MouseMoveType")
        .and_then(|m| m.text())
        .map(str::trim)
    {
        Some("absolute" | "1") => Some(1),
        Some("foreground" | "2") => Some(2),
        Some("relative" | "3") => Some(3),
        None | Some("none" | "0") => None,
        _ => bail!("Unknown movement type"),
    };
    // The old migration format stores a tracking mode on each point,
    // with the screen and foreground IDs reversed from editor format 4.
    let mut legacy = None;
    for sample in list
        .descendants()
        .filter(|n| n.has_tag_name("MouseMovementEvent"))
    {
        if let Some(mode) = text(sample, "Type") {
            let current = match mode {
                "1" => 2,
                "2" => 1,
                "3" => 3,
                _ => bail!("Unknown legacy pointer tracking setting"),
            };
            ensure!(
                legacy.is_none_or(|m| m == current),
                "Mixed pointer tracking modes"
            );
            legacy = Some(current);
        }
    }
    ensure!(
        legacy.is_none() || from_header.or(from_root).is_none_or(|v| Some(v) == legacy),
        "Conflicting legacy mouse movement modes"
    );
    ensure!(
        from_header.is_none() || from_root.is_none() || from_header == from_root,
        "Conflicting mouse movement modes"
    );
    from_header
        .or(from_root)
        .or(legacy)
        .context("Missing mouse movement mode")
}

pub(in crate::synapse) fn sample_delay(
    ms: f64,
    remainder: &mut f64,
    steps: &mut Vec<Step>,
) -> Result<()> {
    ensure!(
        (0.0..=f64::from(u32::MAX)).contains(&ms),
        "Invalid pointer delay"
    );
    let mut delay = ms.round();
    *remainder += ms - delay;
    if *remainder > 1. {
        delay += 1.;
        *remainder -= 1.;
    }
    if *remainder < -1. {
        delay -= 1.;
        *remainder += 1.;
    }
    ensure!(delay <= f64::from(u32::MAX), "Pointer delay overflow");
    if delay > 0. {
        steps.push(Step::Delay(delay as u32));
    }
    ensure!(steps.len() <= 100_000, "Too many movement events");
    Ok(())
}

pub(super) fn samples(
    e: Node<'_, '_>,
    mode: u8,
    canvas: Canvas,
    steps: &mut Vec<Step>,
) -> Result<()> {
    let mouse = child(e, "MouseEvent")
        .or_else(|| child(e, "MouseMovement"))
        .context("Missing movement data")?;
    let start = steps.len();
    let mut remainder = 0.;
    for b in mouse.children().filter(|n| n.is_element()) {
        ensure!(
            b.has_tag_name("Buffer") || b.has_tag_name("MouseMovementEvent"),
            "Unexpected movement element"
        );
        let number = |key, old| text(b, key).or_else(|| text(b, old));
        // Synapse 3's MouseMovementEvent uses XML DefaultValue(0) on both
        // axes, so an entirely horizontal stroke can omit every Y element.
        let axis = |key, old| -> Result<f64> {
            if b.has_tag_name("MouseMovementEvent")
                && child(b, key).is_none()
                && child(b, old).is_none()
            {
                return Ok(0.);
            }
            Ok(number(key, old)
                .with_context(|| format!("Missing movement {old}"))?
                .parse()?)
        };
        let x = axis("x", "X")?;
        let y = axis("y", "Y")?;
        steps.push(canvas.decode(mode, x, y)?);
        let ms = number("time", "Delay").unwrap_or("0").parse::<f64>()?;
        sample_delay(ms, &mut remainder, steps)?;
    }
    ensure!(steps.len() > start, "Empty movement buffer");
    Ok(())
}

#[cfg(test)]
#[test]
fn only_legacy_movement_defaults_an_omitted_axis_to_zero() -> Result<()> {
    let canvas = Canvas {
        screen: None,
        scale: 1.,
    };
    let xml = "<MacroEvent><MouseMovement>
        <MouseMovementEvent><Type>3</Type><X>4</X></MouseMovementEvent>
        <MouseMovementEvent><Type>3</Type><Y>-3</Y></MouseMovementEvent>
    </MouseMovement></MacroEvent>";
    let read = |s: &str| -> Result<Vec<Step>> {
        let doc = roxmltree::Document::parse(s)?;
        let mut steps = Vec::new();
        samples(doc.root_element(), 3, canvas, &mut steps)?;
        Ok(steps)
    };
    assert_eq!(read(xml)?, [Step::Offset(4, 0), Step::Offset(0, -3)]);
    assert!(read(&xml.replace("MouseMovementEvent", "Buffer")).is_err());
    assert!(read(&xml.replace("<X>", "<Y/><X>")).is_err());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{parse_at, resolve};
    use super::*;
    fn samples_at(mode: &str, x: &str) -> Result<Vec<Step>> {
        let xml = format!(
            "<Macro><Name>Pointer</Name><MacroEvents><MacroEvent><Type>actionBar</Type><recordProfile><mmtSetting>{mode}</mmtSetting></recordProfile></MacroEvent>
            <MacroEvent><Type>3</Type><MouseEvent><Buffer><x>{x}</x><y>30</y><time>12.4</time></Buffer>
            <Buffer><x>3</x><y>0</y><time>4.4</time></Buffer><Buffer><x>6</x><y>0</y><time>0.4</time></Buffer></MouseEvent></MacroEvent></MacroEvents></Macro>"
        );
        let seq = resolve(parse_at(xml.as_bytes(), || Canvas {
            screen: Some([120, 60]),
            scale: 1.5,
        })?)?
        .remove(0);
        let [Step::Path(p)] = seq.steps.as_slice() else {
            panic!("Expected a single recorded path")
        };
        assert_eq!(seq.duration_range_ms().1, 17);
        Ok(p.events().collect())
    }
    #[test]
    fn xml_coordinate_conversion_requires_only_display_dimensions() -> Result<()> {
        let canvas = Canvas {
            screen: Some([1920, 1080]),
            scale: 1.,
        };
        let [x, y] = canvas.pixels(12345, 23456)?;
        assert_eq!(canvas.decode(1, x, y)?, Step::Cursor(12345, 23456));
        assert_eq!(canvas.decode(2, x, y)?, Step::Foreground(12345, 23456));
        for screen in [None, Some([1920, 0]), Some([-1, 1080])] {
            let missing = Canvas { screen, ..canvas };
            assert!(missing.pixels(12345, 23456).is_err());
            assert!(missing.decode(1, x, y).is_err());
            assert_eq!(missing.decode(3, 10., -5.)?, Step::Offset(10, -5));
        }
        Ok(())
    }

    #[test]
    fn movement_samples_use_pixels_and_ms_with_fractional_carry() -> Result<()> {
        assert_eq!(samples_at("1", "60")?[0], Step::Cursor(32768, 32768));
        assert_eq!(samples_at("2", "120")?[0], Step::Foreground(65535, 32768));
        assert_eq!(
            samples_at("3", "-6")?,
            vec![
                Step::Offset(-4, 20),
                Step::Delay(12),
                Step::Offset(2, 0),
                Step::Delay(4),
                Step::Offset(4, 0),
                Step::Delay(1)
            ]
        );
        for (mode, x) in [("0", "60"), ("1", "-1"), ("2", "121"), ("3", "NaN")] {
            assert!(samples_at(mode, x).is_err());
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn migration_points_keep_their_space_and_sample_delay() -> Result<()> {
    use super::{parse_at, resolve};
    let read = |a, b| -> Result<_> {
        let xml = format!(
            r#"<Macro><Version>3</Version><Name>Stroke</Name><MacroEvents>
          <MacroEvent><Type>3</Type><Delay>410</Delay><MouseMovement>
            <MouseMovementEvent><Type>{a}</Type><X>20</X><Y>15</Y><Delay>13</Delay></MouseMovementEvent>
            <MouseMovementEvent><Type>{b}</Type><X>10</X><Y>0</Y><Delay>4</Delay></MouseMovementEvent>
          </MouseMovement></MacroEvent></MacroEvents></Macro>"#
        );
        let seq = resolve(parse_at(xml.as_bytes(), || Canvas {
            screen: Some([40, 30]),
            scale: 1.,
        })?)?
        .remove(0);
        assert_eq!(seq.duration_range_ms().1, 17);
        let [Step::Path(p)] = seq.steps.as_slice() else {
            panic!("expected a recorded stroke")
        };
        Ok(p.events().next().unwrap())
    };
    assert_eq!(read(1, 1)?, Step::Foreground(32768, 32768));
    assert_eq!(read(2, 2)?, Step::Cursor(32768, 32768));
    assert_eq!(read(3, 3)?, Step::Offset(20, 15));
    assert!(read(1, 2).is_err());
    assert!(read(4, 4).is_err());
    Ok(())
}
