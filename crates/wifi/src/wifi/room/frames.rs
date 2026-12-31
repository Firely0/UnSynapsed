//! One physical LED order per Aether product. The light bar's center gap
//! exists only on screen. A standing bar has its own reversed output.
use super::*;
use crate::studio::layout::{Cell, Layout};
use unsynapsed_engine::chroma::Frame;

pub(super) struct Canvas {
    pub(super) geometry: Layout,
    pub(super) wave: Option<Layout>,
    runs: Vec<Run>,
}

// Wire dimensions include every detected LED. A user can leave a tail
// unassigned on the strip, including after adding an extension.
struct Run {
    region: u8,
    rows: u8,
    cols: u8,
    cells: std::ops::Range<usize>,
}
impl Run {
    fn new(region: u8, rows: u8, cols: u8, cells: std::ops::Range<usize>) -> Self {
        Self {
            region,
            rows,
            cols,
            cells,
        }
    }
    fn count(&self) -> usize {
        usize::from(self.rows) * usize::from(self.cols)
    }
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
                runs.push(Run::new(5, 10, 8, 0..points.len()));
            }
            0x30e | 0x30f => {
                points.push([0, 0]);
                runs.push(Run::new(5, 1, 1, 0..points.len()));
            }
            room_lights::STRIP => {
                let n = length
                    .filter(|&v| (1..=strip::LIMIT).contains(&v))
                    .context("Check the strip length before streaming")?;
                points = bends.positions(n);
                runs.push(Run::new(26, 1, n, 0..points.len()));
            }
            0x316 => {
                points.extend((0..40).map(|x| [if x < 20 { x } else { x + 10 }, 0]));
                runs.push(Run::new(0, 1, 40, 0..points.len()));
            }
            0x317 => {
                for x in 0..2 {
                    let start = points.len();
                    points.extend((0..30).rev().map(|y| [u16::from(x) * 14, y]));
                    runs.push(Run::new(16 + x, 1, 30, start..points.len()));
                }
            }
            _ => anyhow::bail!("This light requires another frame format"),
        }
        let w = 1 + points.iter().map(|p| p[0]).max().unwrap_or_default();
        let h = 1 + points.iter().map(|p| p[1]).max().unwrap_or_default();
        let unit = 4096 / w.max(h);
        let mut cells = Vec::with_capacity(points.len());
        for run in &runs {
            let range = run.cells.clone();
            let count = run.count();
            ensure!(
                range.start == cells.len()
                    && !range.is_empty()
                    && range.end <= points.len()
                    && (range.len() == count || (pid == room_lights::STRIP && range.len() < count)),
                "Invalid LED matrix dimensions"
            );
            for &[x, y] in &points[range] {
                cells.push(Cell {
                    id: cells.len() as u16,
                    region: run.region,
                    key: None,
                    groups: 0,
                    bounds: [x * unit + unit / 2, y * unit + unit / 2, unit, unit],
                    leds: vec![],
                });
            }
        }
        let geometry = Layout {
            frames: true,
            key_span: None,
            horizontal_key_span: None,
            rows: h as u8,
            cols: w as u8,
            cells,
            size: [w * unit, h * unit],
            outline: 0,
            design_size: 4096,
        };
        Ok(Self {
            geometry,
            wave: None,
            runs,
        })
    }
    pub(super) fn render(
        &self,
        t: &Timeline,
        time: u32,
        peak: impl Into<crate::meter::Signal> + Copy,
        game: Option<&Frame>,
        send: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        self.encode(
            |run, cell, index| {
                let color = match game {
                    Some(frame) => frame.cell(&self.geometry, cell, index),
                    None => {
                        let layout = self.wave.as_ref().unwrap_or(&self.geometry);
                        let point = layout
                            .cells
                            .get(index)
                            .context("Invalid LED matrix dimensions")?;
                        t.pixel(time, run.region, layout, point, peak)?
                    }
                };
                Ok(color.map(|x| ((u16::from(x) * u16::from(t.level) + 50) / 100) as u8))
            },
            send,
        )
    }
    pub(super) fn screen(
        &self,
        colors: &[crate::studio::Rgb],
        send: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            colors.len() == self.geometry.cells.len(),
            "Invalid LED matrix dimensions"
        );
        self.encode(|_, _, i| Ok(colors[i]), send)
    }
    fn encode(
        &self,
        mut color: impl FnMut(&Run, &Cell, usize) -> Result<crate::studio::Rgb>,
        mut send: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        for run in &self.runs {
            let assigned = self
                .geometry
                .cells
                .get(run.cells.clone())
                .context("Invalid LED matrix dimensions")?;
            // Zero-fill the unassigned tail for Studio and Chroma Link, as
            // for section identification. Never address another position.
            let mut rgb = vec![[0; 3]; run.count()];
            for (i, (cell, dst)) in assigned.iter().zip(&mut rgb).enumerate() {
                let index = run.cells.start + i;
                *dst = color(run, cell, index)?;
            }
            send(&protocol::frame_v2(run.region, run.rows, run.cols, &rgb)?)?;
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
    fn spectrum_follows_strip_geometry_and_never_lights_an_unassigned_tail() -> Result<()> {
        use crate::meter::{Mode, Signal};
        use crate::studio::{Kind, Layer};
        let t = Timeline {
            level: 100,
            layers: vec![Layer::new(Kind::Audio, 4000)],
            ..Default::default()
        };
        let board = Canvas::for_light(room_lights::STRIP, Some(96), strip::Layout::split(48, 0))?;
        for low in [true, false] {
            let bars = std::array::from_fn(|i| if (i < 16) == low { 60 } else { 0 });
            let signal = Signal::synthetic(Mode::Spectrum, 1., bars);
            let mut seen = 0;
            board.render(&t, 0, signal, None, |bytes| {
                seen += 1;
                assert_eq!(bytes.len(), 16 + 96 * 3);
                let colors = bytes[14..bytes.len() - 2].chunks_exact(3);
                for (i, rgb) in colors.enumerate() {
                    assert_eq!(rgb != [0; 3], i < 48 && (i < 24) == low, "LED {i}");
                }
                Ok(())
            })?;
            assert_eq!(seen, 1);
        }
        Ok(())
    }

    #[test]
    fn hardware_only_key_light_cannot_inherit_a_single_cell_aether_player() {
        let key = crate::wifi::KEY_LIGHT;
        assert!(room_lights::supported(key));
        assert!(!room_lights::supports_stream(key));
        for n in [None, Some(1), Some(80)] {
            assert!(Canvas::for_light(key, n, strip::Layout::default()).is_err());
        }
        for pid in [0x30d, 0x30e, 0x30f, room_lights::STRIP, 0x316, 0x317] {
            assert!(room_lights::supports_stream(pid));
            assert!(Canvas::for_light(pid, Some(80), strip::Layout::default()).is_ok());
        }
    }

    #[test]
    fn shortened_and_resized_strips_keep_the_full_packet_with_unassigned_leds_off() -> Result<()> {
        let game = unsynapsed_engine::chroma::fixture(
            unsynapsed_engine::chroma::Kind::Link,
            serde_json::json!({"effect":"CHROMA_CUSTOM","param":[255,255,255,255,255]}),
        );
        let mut t = Timeline {
            level: 100,
            ..Default::default()
        };
        t.layers[0].kind = crate::studio::Kind::Static;
        t.layers[0]
            .stops
            .values_mut()
            .for_each(|c| *c = [20, 40, 60]);
        assert!(compatible(&t));
        let mut short = strip::Layout::split(48, 1);
        assert!(short.set(0, 48, 23));
        let mut balanced = short;
        assert!(balanced.set(1, 48, 25));
        for (layout, detected, lit) in [
            (short, 48, 47),
            (balanced, 48, 48),
            (strip::Layout::split(48, 2), 96, 48),
            (strip::Layout::split(96, 2), 48, 48),
            (strip::Layout::default(), 240, 240),
            (strip::Layout::split(1, 0), 240, 1),
        ] {
            let board = Canvas::for_light(room_lights::STRIP, Some(detected), layout)?;
            assert_eq!(board.geometry.cells.len(), lit);
            for (source, color) in [
                (None, [20, 40, 60]),
                (Some(game.frame.as_ref()), [255, 0, 0]),
            ] {
                let mut packets = 0;
                board.render(&t, 0, 0., source, |bytes| {
                    packets += 1;
                    assert_eq!(bytes.len(), 16 + 3 * usize::from(detected));
                    assert_eq!(bytes[8..14], [26, 132, 0, 0, 0, detected - 1]);
                    let rgb = &bytes[14..bytes.len() - 2];
                    for (i, p) in rgb.chunks_exact(3).enumerate() {
                        assert_eq!(p, if i < lit { color } else { [0; 3] });
                    }
                    Ok(())
                })?;
                assert_eq!(packets, 1);
            }
        }
        Ok(())
    }

    #[test]
    fn missing_strip_cells_or_invalid_reports_cannot_send_a_partial_frame() -> Result<()> {
        let make = |n| Canvas::for_light(room_lights::STRIP, n, strip::Layout::default());
        for n in [None, Some(0), Some(241)] {
            assert!(make(n).is_err());
        }
        let mut board = make(Some(48))?;
        board.geometry.cells.pop();
        assert!(
            board
                .render(&Timeline::default(), 0, 0., None, |_| panic!(
                    "sent a frame"
                ))
                .is_err()
        );
        Ok(())
    }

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
