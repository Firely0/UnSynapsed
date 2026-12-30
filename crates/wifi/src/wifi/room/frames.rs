//! One physical LED order per Aether product. The light bar's center gap
//! exists only on screen. A standing bar has its own reversed output.
use super::*;
use crate::studio::layout::{Cell, Layout};
use unsynapsed_engine::chroma::Frame;

pub(super) struct Canvas {
    pub(super) geometry: Layout,
    runs: Vec<(u8, u8, u8, usize)>,
}
pub fn compatible(t: &Timeline) -> bool {
    t.layers.iter().all(|l| {
        !l.enabled()
            || (l.target.is_none()
                && l.mask.is_empty()
                && l.pixels.is_none()
                && l.kind != crate::studio::Kind::Battery
                && !l.uses_keys()
                && (l.kind != crate::studio::Kind::Audio || crate::meter::AVAILABLE))
    }) && t.layers.iter().any(|l| l.enabled())
        && t.validate().is_ok()
}

impl Canvas {
    pub(super) fn for_light(pid: u16, length: Option<u8>, bends: strip::Layout) -> Result<Self> {
        // Coordinates are indexed by wire order, not by screen order.
        let mut points: Vec<[u16; 2]> = Vec::new();
        let mut runs = vec![];
        match pid {
            0x30d => {
                for y in 0..10 {
                    for x in 0..8 {
                        points.push([((x + 7) % 8) * 5, y * 3]);
                    }
                }
                runs.push((5, 10, 8, 0));
            }
            0x30e | 0x30f => {
                points.push([0, 0]);
                runs.push((5, 1, 1, 0));
            }
            room_lights::STRIP => {
                let n = length
                    .filter(|&v| (1..=strip::LIMIT).contains(&v))
                    .context("Check the strip length before streaming")?;
                points = bends.positions(n);
                runs.push((26, 1, n, 0));
            }
            0x316 => {
                points.extend((0..40).map(|x| [if x < 20 { x } else { x + 10 }, 0]));
                runs.push((0, 1, 40, 0));
            }
            0x317 => {
                for x in 0..2 {
                    runs.push((16 + x, 1, 30, points.len()));
                    points.extend((0..30).rev().map(|y| [u16::from(x) * 14, y]));
                }
            }
            _ => anyhow::bail!("This light requires another frame format"),
        }
        let w = 1 + points.iter().map(|p| p[0]).max().unwrap_or_default();
        let h = 1 + points.iter().map(|p| p[1]).max().unwrap_or_default();
        let unit = 4096 / w.max(h);
        let mut cells = Vec::with_capacity(points.len());
        for (i, [x, y]) in points.into_iter().enumerate() {
            let region = runs.iter().rev().find(|a| a.3 <= i).unwrap().0;
            cells.push(Cell {
                id: i as u16,
                region,
                key: None,
                groups: 0,
                bounds: [x * unit + unit / 2, y * unit + unit / 2, unit, unit],
                leds: vec![],
            });
        }
        let geometry = Layout {
            frames: true,
            key_span: None,
            rows: h as u8,
            cols: w as u8,
            cells,
            size: [w * unit, h * unit],
            outline: 0,
            design_size: 4096,
        };
        Ok(Self { geometry, runs })
    }
    pub(super) fn render(
        &self,
        t: &Timeline,
        time: u32,
        peak: f32,
        game: Option<&Frame>,
        mut send: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        for &(region, rows, cols, offset) in &self.runs {
            let mut rgb = vec![[0; 3]; usize::from(rows) * usize::from(cols)];
            for (i, dst) in rgb.iter_mut().enumerate() {
                let index = offset + i;
                let cell = &self.geometry.cells[index];
                let color = match game {
                    Some(frame) => frame.cell(&self.geometry, cell, index),
                    None => t.pixel(time, region, &self.geometry, cell, peak)?,
                };
                *dst = color.map(|x| ((u16::from(x) * u16::from(t.level) + 50) / 100) as u8);
            }
            send(&protocol::frame_v2(region, rows, cols, &rgb)?)?;
        }
        Ok(())
    }
}
pub(super) fn identify(n: u8, segment: std::ops::Range<u8>, lit: bool) -> Result<Vec<u8>> {
    ensure!(
        n <= strip::LIMIT && segment.start < segment.end && segment.end <= n,
        "Read the strip again before identifying a section"
    );
    let mut colors = vec![[0; 3]; usize::from(n)];
    if lit {
        colors[usize::from(segment.start)..usize::from(segment.end)].fill([255; 3]);
    }
    protocol::frame_v2(26, 1, n, &colors)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extension_uses_big_endian_total_and_only_the_selected_section() {
        for (n, run) in [(48, 12..24), (96, 23..43), (240, 200..240)] {
            let bytes = identify(n, run.clone(), true).unwrap();
            let end = bytes.len() - 2;
            assert_eq!(
                u16::from_be_bytes([bytes[2], bytes[3]]),
                16 + 3 * u16::from(n)
            );
            assert_eq!(bytes[5], (6 + usize::from(n) * 3) as u8);
            assert_eq!(bytes[6..14], [15, 7, 26, 132, 0, 0, 0, n - 1]);
            for (i, p) in bytes[14..end].chunks_exact(3).enumerate() {
                assert_eq!(
                    p,
                    if run.contains(&(i as u8)) {
                        [255; 3]
                    } else {
                        [0; 3]
                    }
                );
            }
            assert_eq!(bytes[2..].iter().fold(0u8, |a, b| a ^ b), 0);
            assert!(
                identify(n, run, false).unwrap()[14..end]
                    .iter()
                    .all(|&v| v == 0)
            );
        }
        assert!(identify(241, 0..240, true).is_err());
        assert!(identify(1, 1..2, false).is_err());
        assert!(protocol::frame_v2(26, 1, 3, &[[0; 3]; 2]).is_err());
    }
    #[test]
    fn aether_link_uses_the_base_on_a_bulb_and_segments_on_the_existing_bar_layout() {
        let game = unsynapsed_engine::chroma::fixture(
            unsynapsed_engine::chroma::Kind::Link,
            serde_json::json!({"effect":"CHROMA_CUSTOM","param":[255,0x00ff00,0,0,0xff0000]}),
        );
        let t = Timeline {
            level: 50,
            ..Default::default()
        };
        let render = |pid| {
            let board = Canvas::for_light(pid, None, strip::Layout::default()).unwrap();
            let mut bytes = Vec::new();
            board
                .render(&t, 0, 0., Some(&game.frame), |b| {
                    bytes.extend_from_slice(b);
                    Ok(())
                })
                .unwrap();
            bytes
        };
        let bulb = render(0x30f);
        assert_eq!(&bulb[14..17], &[128, 0, 0]);
        let bar = render(0x316);
        assert_eq!(&bar[14..17], &[0, 128, 0]);
        assert_eq!(&bar[14 + 19 * 3..14 + 20 * 3], &[128, 0, 0]);
        assert_eq!(&bar[14 + 39 * 3..14 + 40 * 3], &[0, 0, 128]);
    }

    #[test]
    fn regions_and_the_bar_gap_follow_engine_coordinates() {
        for (pid, count, channels) in [
            (781, 80, vec![5]),
            (782, 1, vec![5]),
            (783, 1, vec![5]),
            (784, 48, vec![26]),
            (790, 40, vec![0]),
            (791, 60, vec![16, 17]),
        ] {
            let c = Canvas::for_light(pid, Some(48), strip::Layout::default()).unwrap();
            let cells = &c.geometry.cells;
            assert_eq!(cells.len(), count);
            if pid == 781 {
                assert!(cells[0].bounds[0] > cells[7].bounds[0]);
            }
            if pid == 790 {
                assert!(cells[20].bounds[0] - cells[19].bounds[0] > 10 * cells[19].bounds[2]);
            }
            if pid == 791 {
                assert!(cells[0].bounds[1] > cells[29].bounds[1]);
            }
            let mut ids = vec![];
            c.render(&Timeline::default(), 0, 0., None, |b| {
                ids.push(b[8]);
                Ok(())
            })
            .unwrap();
            assert_eq!(ids, channels);
        }
    }
}
