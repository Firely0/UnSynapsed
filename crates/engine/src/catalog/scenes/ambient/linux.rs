use super::native::{Grid, HEIGHT, Scanlines, WIDTH};
use super::*;
use anyhow::Context;
use monitors::Screen;
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        dpms,
        randr::{ConnectionExt as _, MonitorInfo},
        screensaver,
        xproto::{self, ConnectionExt as _, ImageFormat, ImageOrder},
    },
    rust_connection::RustConnection,
};

// One source pixel spans WIDTH units and each horizontal tile spans
// pixels.len() units. Split boundary pixels by actual overlap. Tiny
// selections may repeat a row, but never request that scanline twice.
fn scanline(grid: &mut Grid, y: usize, rows: usize, pixels: &[Rgb]) -> Result<()> {
    let n = pixels.len();
    ensure!(n > 0, "Could not read the selected screen region.");
    let first = (y * HEIGHT + rows / 2) / rows;
    let end = ((y + 1) * HEIGHT + rows / 2) / rows;
    let mut row = [[0; 3]; WIDTH];
    for (x, tile) in row.iter_mut().enumerate() {
        let a = x * n;
        let b = a + n;
        let mut sum = [0; 3];
        for (i, pixel) in pixels[a / WIDTH..b.div_ceil(WIDTH)].iter().enumerate() {
            let left = (a / WIDTH + i) * WIDTH;
            let weight = b.min(left + WIDTH) - a.max(left);
            for (value, channel) in sum.iter_mut().zip(*pixel) {
                *value += usize::from(channel) * weight;
            }
        }
        *tile = sum.map(|v| ((v + n / 2) / n) as u8);
    }
    for dest in grid.0[first * WIDTH..end * WIDTH].chunks_exact_mut(WIDTH) {
        dest.copy_from_slice(&row);
    }
    Ok(())
}

struct Desktop {
    connection: RustConnection,
    index: usize,
    display: String,
}

pub(super) fn local_display(raw: &str) -> Option<&str> {
    let name = raw
        .strip_prefix("unix/")
        .or_else(|| raw.strip_prefix("unix"))
        .unwrap_or(raw);
    crate::foreground::x11::local_display(name).then_some(name)
}

fn connect() -> Result<Desktop> {
    ensure!(!crate::TEST_SUPPORT, "Cannot enumerate active displays");
    ensure!(
        !crate::foreground::LINUX_SESSION.wayland,
        "Ambient requires access to the display. Choose an X11 session to use this effect."
    );
    let raw = std::env::var("DISPLAY").unwrap_or_default();
    let display = local_display(&raw).context("Ambient requires a local display.")?;
    // A bare :N can fall back to TCP. Pin both discovery and sampling to
    // the validated local Unix socket without consulting DISPLAY again.
    let display = format!("unix/{display}");
    let (connection, index) =
        x11rb::connect(Some(&display)).context("Ambient requires a local X11 desktop.")?;
    ensure!(
        index < connection.setup().roots.len(),
        "Cannot enumerate active displays"
    );
    Ok(Desktop {
        connection,
        index,
        display,
    })
}

fn screens(mut info: Vec<MonitorInfo>, generation: impl std::hash::Hash) -> Result<Vec<Monitor>> {
    ensure!(
        info.len() <= monitors::LIMIT,
        "Cannot enumerate active displays"
    );
    // XRandR permits a desktop without a designated primary. Preserve its
    // first active monitor as the old primary-only effect's default.
    if !info.iter().any(|m| m.primary)
        && let Some(first) = info.first_mut()
    {
        first.primary = true;
    }
    let screens = info
        .into_iter()
        .map(|mut m| {
            m.outputs.sort_unstable();
            Screen::new(
                m.name.into(),
                [m.x.into(), m.y.into()],
                [m.width.into(), m.height.into()],
                m.primary,
                (m.outputs, m.width_in_millimeters, m.height_in_millimeters),
            )
        })
        .collect();
    monitors::layout(screens, generation)
}

fn visible(saver: Option<u8>, power: Option<(bool, dpms::DPMSMode)>) -> bool {
    saver.is_none_or(|s| {
        matches!(
            screensaver::State::from(s),
            screensaver::State::OFF | screensaver::State::DISABLED
        )
    }) && power.is_none_or(|(enabled, mode)| !enabled || mode == dpms::DPMSMode::ON)
}

impl Desktop {
    fn guard(&self) -> Result<()> {
        let c = &self.connection;
        // Extensions can be absent independently. If the server advertises
        // one, a failed read or an unknown state cannot authorize capture.
        let saver = if c
            .extension_information(screensaver::X11_EXTENSION_NAME)?
            .is_some()
        {
            Some(screensaver::query_info(c, self.root().root)?.reply()?.state)
        } else {
            None
        };
        let power = if c.extension_information(dpms::X11_EXTENSION_NAME)?.is_some()
            && dpms::capable(c)?.reply()?.capable
        {
            let state = dpms::info(c)?.reply()?;
            Some((state.state, state.power_level))
        } else {
            None
        };
        ensure!(visible(saver, power), "{}", monitors::INACTIVE);
        Ok(())
    }

    fn root(&self) -> &xproto::Screen {
        &self.connection.setup().roots[self.index]
    }

    fn list(&self) -> Result<Vec<Monitor>> {
        let root = self.root();
        let resources = self
            .connection
            .randr_get_screen_resources_current(root.root)?;
        let active = self.connection.randr_get_monitors(root.root, true)?;
        let resources = resources.reply()?;
        screens(
            active.reply()?.monitors,
            (
                &self.display,
                root.root,
                root.width_in_pixels,
                root.height_in_pixels,
                resources.timestamp,
                resources.config_timestamp,
            ),
        )
    }
}

pub(super) fn discover() -> Result<Vec<Monitor>> {
    connect()?.list()
}

pub(super) fn color(
    area: Area,
    output: Option<(&mut Grid, Scanlines)>,
    monitor: Option<Monitor>,
) -> Result<Rgb> {
    let desktop = connect()?;
    let (grid, lines) = match output {
        Some((grid, lines)) => (Some(grid), lines),
        None => (None, Scanlines::default()),
    };
    monitors::guarded_capture(
        monitor,
        grid,
        || desktop.list(),
        |_| desktop.guard(),
        |screen, output| read(&desktop, screen, area, lines, output),
    )
}

// The root uses unsigned extents, while GetImage origins are signed 16-bit.
// Check the complete request set before asking the server for any pixel.
fn scan_rows(
    screen: Screen,
    area: Area,
    bounds: [u16; 2],
    lines: Scanlines,
) -> Result<(i16, u16, Vec<i16>)> {
    let [x, y, w, h] = screen.desktop_rect(area)?;
    ensure!(
        x >= 0 && y >= 0 && x + w <= bounds[0].into() && y + h <= bounds[1].into(),
        "Selected region outside the desktop"
    );
    let x = i16::try_from(x).context("Selected region outside the desktop")?;
    let positions = lines
        .positions(h)
        .map(|row| i16::try_from(y + row))
        .collect::<Result<Vec<_>, _>>()
        .context("Selected region outside the desktop")?;
    Ok((x, w as u16, positions))
}

fn read(
    desktop: &Desktop,
    screen: Screen,
    area: Area,
    lines: Scanlines,
    mut grid: Option<&mut Grid>,
) -> Result<Rgb> {
    let c = &desktop.connection;
    let setup = c.setup();
    let root = desktop.root();
    let view = root
        .allowed_depths
        .iter()
        .flat_map(|m| m.visuals.iter())
        .find(|v| v.visual_id == root.root_visual)
        .context("Cannot read the desktop colors")?;
    let masks = [view.red_mask, view.green_mask, view.blue_mask];
    ensure!(
        masks.iter().all(|m| *m != 0)
            && setup
                .pixmap_formats
                .iter()
                .any(|f| f.depth == root.root_depth && f.bits_per_pixel == 32),
        "This screen uses an unsupported pixel format."
    );
    let (x, w, positions) = scan_rows(
        screen,
        area,
        [root.width_in_pixels, root.height_in_pixels],
        lines,
    )?;
    let rows = positions.len();
    let mut requests = Vec::with_capacity(rows);
    for y in positions {
        crate::catalog::scenes::require_management()?;
        requests.push(c.get_image(ImageFormat::Z_PIXMAP, root.root, x, y, w, 1, u32::MAX)?);
    }
    c.flush()?;
    let mut sample = Vec::with_capacity(rows);
    let mut line = Vec::new();
    for (y, req) in requests.into_iter().enumerate() {
        let r = req.reply()?;
        ensure!(
            r.depth == root.root_depth && r.data.len() == w as usize * 4,
            "Display changed while sampling"
        );
        let pixels = r.data.chunks_exact(4).map(|p| {
            let b = [p[0], p[1], p[2], p[3]];
            let value = if setup.image_byte_order == ImageOrder::LSB_FIRST {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            };
            masks.map(|m| ((u64::from(value & m) * 255) / u64::from(m)) as u8)
        });
        if let Some(grid) = grid.as_deref_mut() {
            line.clear();
            line.extend(pixels);
            scanline(grid, y, rows, &line)?;
            sample.push(mean(line.iter().copied())?);
        } else {
            sample.push(mean(pixels)?);
        }
    }
    mean(sample.into_iter())
}

#[cfg(test)]
mod tests {
    use super::native::TILES;
    use super::*;

    #[test]
    fn x11_blanking_or_a_low_power_screen_stops_even_with_a_valid_layout() {
        use dpms::DPMSMode as Mode;
        use screensaver::State;
        assert!(visible(None, None));
        for state in [State::OFF, State::DISABLED] {
            assert!(visible(Some(state.into()), Some((true, Mode::ON))));
            assert!(visible(Some(state.into()), Some((false, Mode::OFF))));
            for level in [Mode::OFF, Mode::STANDBY, Mode::SUSPEND, Mode::from(99u16)] {
                assert!(!visible(Some(state.into()), Some((true, level))));
            }
        }
        for state in [State::ON, State::CYCLE, State::from(99u8)] {
            assert!(!visible(Some(state.into()), None));
        }
    }

    #[test]
    fn randr_primary_and_output_mapping_are_bound_to_the_current_desktop() -> Result<()> {
        let first = MonitorInfo {
            name: 12,
            x: 1920,
            width: 1920,
            height: 1080,
            outputs: vec![3, 5],
            ..Default::default()
        };
        let other = MonitorInfo {
            name: 11,
            x: 0,
            outputs: vec![8],
            ..first.clone()
        };
        let fallback = screens(vec![first.clone(), other.clone()], 5)?;
        assert!(fallback[0].primary());
        let rgb = monitors::capture(
            None,
            None,
            || Ok(fallback.clone()),
            |screen, _| {
                assert_eq!(
                    screen.desktop_rect(Area([0, 0, 100, 100]))?,
                    [1920, 0, 1920, 1080]
                );
                Ok([1; 3])
            },
        )?;
        assert_eq!(rgb, [1; 3]);
        let main = MonitorInfo {
            primary: true,
            ..other
        };
        let list = screens(vec![first.clone(), main.clone()], 5)?;
        assert_ne!(list, fallback);
        assert_ne!(screens(vec![first.clone(), main.clone()], 6)?, list);
        let reordered = MonitorInfo {
            outputs: vec![5, 3],
            ..first.clone()
        };
        assert_eq!(screens(vec![main.clone(), reordered], 5)?, list);
        let replaced = MonitorInfo {
            outputs: vec![5, 9],
            ..first
        };
        let changed = screens(vec![main, replaced], 5)?;
        assert!(
            monitors::capture(
                Some(list[1]),
                None,
                || Ok(changed.clone()),
                |_, _| { panic!("must not read from a replaced output") }
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn all_scan_lines_fit_the_selected_region_and_x11_coordinates() -> Result<()> {
        let whole = Area([0, 0, 100, 100]);
        let bounds = [7040, 1800];
        let right = Screen::new(2, [1920, 120], [5120, 1440], false, ());
        let lines = Scanlines::default();
        let (x, width, rows) = scan_rows(right, Area([25, 25, 75, 75]), bounds, lines)?;
        assert_eq!((x, width), (3200, 2560));
        assert_eq!(rows.len(), HEIGHT);
        assert_eq!((rows[0], rows[HEIGHT - 1]), (495, 1185));
        let tiny = Screen::new(3, [7039, 1799], [1, 1], false, ());
        assert_eq!(
            scan_rows(tiny, whole, bounds, lines)?,
            (7039, 1, vec![1799])
        );
        assert!(scan_rows(right, whole, [7039, 1800], lines).is_err());
        for origin in [[-1, 0], [0, -1], [32768, 0], [0, 32767]] {
            let screen = Screen::new(4, origin, [20, 24], false, ());
            assert!(scan_rows(screen, whole, [u16::MAX; 2], lines).is_err());
        }
        Ok(())
    }

    #[test]
    fn scan_lines_fill_tiny_regions_and_preserve_ultrawide_edges() -> Result<()> {
        let mut grid = Grid([[0; 3]; TILES]);
        scanline(&mut grid, 0, 1, &[[255, 0, 0], [0, 0, 255]])?;
        for row in grid.0.chunks_exact(WIDTH) {
            assert!(row[..WIDTH / 2].iter().all(|c| *c == [255, 0, 0]));
            assert!(row[WIDTH / 2..].iter().all(|c| *c == [0, 0, 255]));
        }
        let mut line = vec![[25, 50, 75]; 5120];
        line[..5120 / WIDTH / 2].fill([5, 100, 125]);
        line[5120 - 5120 / WIDTH..].fill([125, 100, 5]);
        scanline(&mut grid, HEIGHT - 1, HEIGHT, &line)?;
        let last = &grid.0[TILES - WIDTH..];
        assert_eq!(last[0], [15, 75, 100]);
        assert_eq!(last[1], [25, 50, 75]);
        assert_eq!(last[WIDTH - 1], [125, 100, 5]);
        assert_eq!(grid.0[0], [255, 0, 0]);
        let mut line = vec![[0; 3]; WIDTH + 1];
        line[0] = [255; 3];
        scanline(&mut grid, 0, HEIGHT, &line)?;
        assert_eq!(grid.0[0], [253; 3]);
        assert_eq!(grid.0[1], [0; 3]);
        Ok(())
    }
}
