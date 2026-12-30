use super::*;
#[cfg(any(windows, target_os = "linux"))]
use platform::Endpoint;

pub(crate) struct Session {
    pub pid: u16,
    #[cfg(any(windows, target_os = "linux"))]
    target: Endpoint,
    #[cfg(any(windows, target_os = "linux"))]
    values: Vec<(Field, Panel)>,
}

#[cfg(any(windows, target_os = "linux"))]
fn target(pid: u16) -> Result<Endpoint> {
    let mut candidates = platform::displays()?;
    ensure!(
        crate::catalog::units::accepts(pid, crate::catalog::units::selected),
        "Choose an individual monitor on the dashboard."
    );
    if let Some(unit) = crate::catalog::units::selected() {
        ensure!(
            unit.pid == pid && pid == FAST,
            "Cannot safely match a USB stand to this display."
        );
        let raw =
            crate::catalog::PRODUCTS[&FAST]
                .open_controls()?
                .request(0x1f, 0, 0x82, 22, &[])?;
        let serial = stand_id(&raw).context("Cannot identify the selected monitor stand")?;
        candidates.retain(|endpoint| endpoint.serial() == Some(serial));
    }
    let mut found = candidates
        .into_iter()
        .filter(|d| series(d.product) == Some(pid));
    let first = found
        .next()
        .context("Connect the display using HDMI, DisplayPort or USB-C")?;
    ensure!(
        found.next().is_none(),
        "Multiple matching display connections. Keep one active video input while changing settings."
    );
    Ok(first)
}

pub(crate) fn open(pid: u16) -> Result<(Session, Readings)> {
    ensure!(supported(pid), "Unsupported monitor");
    #[cfg(any(windows, target_os = "linux"))]
    {
        let endpoint = target(pid)?;
        let mut values = Vec::new();
        // A detected video path may not permit DDC/CI. Retain its OS
        // label after the same identity check. Empty values grant no
        // display writes and cannot grant USB lighting access.
        let rows = read_panel(&endpoint, pid, &mut values).unwrap_or_else(|error| {
            values.clear();
            controls(pid)
                .map(|c| (c, Err(format!("{error:#}"))))
                .collect()
        });
        ensure!(
            endpoint == target(pid)?,
            "Video connection changed during the read"
        );
        Ok((
            Session {
                pid,
                target: endpoint,
                values,
            },
            rows,
        ))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    bail!("Monitor controls unavailable")
}

#[cfg(any(windows, target_os = "linux"))]
fn read_panel(endpoint: &Endpoint, pid: u16, values: &mut Vec<(Field, Panel)>) -> Result<Readings> {
    let mut io = endpoint.open()?;
    let mut rows = Vec::new();
    for c in controls(pid) {
        let Control::Display(field) = c else {
            unreachable!()
        };
        let result = read(&mut io, pid, field).map(|v| {
            values.push((field, v));
            Value::Panel(v)
        });
        rows.push((c, result.map_err(|e| format!("{e:#}"))));
    }
    // Keep the controls visible with the same interlocks as the physical
    // screen. The writer independently checks again on the live path.
    let has = |f| values.iter().find(|r| r.0 == f).map(|r| r.1);
    let hdr = io.hdr_active() && has(Hdr) == Some(Panel::Enabled(true));
    let pip = matches!(has(Multi), Some(Panel::Dual { mode: 1 | 2, .. }));
    let thx = has(Cinema) == Some(Panel::Enabled(true));
    for (control, r) in &mut rows {
        let Control::Display(f) = *control else {
            continue;
        };
        let why = match f {
            Game | Temperature | Cinema | Multi if hdr => "Turn off HDR to edit this setting.",
            Hdr | Adaptive if pip && has(f) == Some(Panel::Enabled(false)) => {
                "Turn off PiP or PBP first."
            }
            Game | Temperature if thx => "Turn off THX Cinema first.",
            Temperature if matches!(has(Game),Some(Panel::Gaming(g)) if g.gamut!=0) => {
                "Choose Native in Color Gamut first."
            }
            Cinema if !thx && matches!(has(Temperature), Some(Panel::Color { preset: 4, .. })) => {
                "Choose a color temperature other than sRGB first."
            }
            _ => continue,
        };
        *r = Err(why.into());
    }
    ensure!(
        !values.is_empty(),
        "No DDC/CI replies. Check the monitor controls and direct video connection."
    );
    Ok(rows)
}

impl Session {
    pub(crate) fn apply(self, c: Change) -> Result<()> {
        ensure!(
            self.pid == c.pid && supported(c.pid),
            "Different monitor selected"
        );
        #[cfg(any(windows, target_os = "linux"))]
        {
            let (Control::Display(f), Value::Panel(before), Value::Panel(after)) =
                (c.control, c.previous, c.next)
            else {
                bail!("Invalid monitor change")
            };
            ensure!(
                self.values.contains(&(f, before)),
                "Refresh display settings first"
            );
            let now = target(c.pid)?;
            ensure!(
                now == self.target,
                "Display connection changed. Refresh before editing."
            );
            write(&mut now.open()?, c.pid, f, before, after)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        bail!("Monitor controls unavailable")
    }
}

/// Last inspection only. Do not expose a monitor path, EDID, serial
/// number or USB identifier, or use these captions for device matching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connections {
    pub pid: u16,
    pub display: Option<String>,
    pub input: Option<&'static str>,
    pub picture: bool,
    pub stand: bool,
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) fn display_name(raw: &str) -> Option<String> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(name) = raw.strip_prefix(r"\\.\") {
        return (name.len() <= 12 && digits(name.strip_prefix("DISPLAY")?))
            .then(|| name.to_owned());
    }
    let (adapter, connector) = raw.strip_prefix("card")?.split_once('-')?;
    (digits(adapter)
        && raw.len() <= 40
        && !connector.is_empty()
        && connector
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then(|| raw.to_owned())
}

impl crate::catalog::Session {
    pub fn display_connections(&self, pid: u16) -> Option<Connections> {
        if !supported(pid) {
            return None;
        }
        #[cfg(any(windows, target_os = "linux"))]
        let (display, input, picture) = match &self.1 {
            Some(crate::catalog::SpecialSession::Display(session)) if session.pid == pid => (
                session.target.output(),
                port(session.target.product)
                    .filter(|p| p.0 == pid)
                    .map(|p| p.1),
                !session.values.is_empty(),
            ),
            _ => (None, None, false),
        };
        #[cfg(not(any(windows, target_os = "linux")))]
        let (display, input, picture) = (None, None, false);
        Some(Connections {
            pid,
            display,
            input,
            picture,
            stand: self.0.as_ref().is_some_and(|(link, _)| link.pid == pid),
        })
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
#[test]
fn display_captions_use_only_the_source_or_connector_never_raw_paths() {
    for (source, name) in [
        (r"\\.\DISPLAY2", "DISPLAY2"),
        ("card1-DP-2", "card1-DP-2"),
        ("card0-HDMI-A-2", "card0-HDMI-A-2"),
    ] {
        assert_eq!(display_name(source).as_deref(), Some(name));
    }
    for invalid in [
        "",
        r"\\?\DISPLAY#RZR1405#serial",
        r"\\.\DISPLAY",
        r"\\.\DISPLAY1#id",
        "card1-",
        "card1-DP/edid",
        "card2-DP-1\n",
        "/sys/class/drm/card0-DP-1",
    ] {
        assert_eq!(display_name(invalid), None);
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
#[test]
fn raptor_labels_never_substitute_stand_for_panel_or_panel_for_stand() {
    use crate::catalog::{Session as Editor, SpecialSession};
    let mut editor = Editor::default();
    assert!(editor.display_connections(0x02b7).is_none());
    for (product, pid, name) in [
        (0x1400, STANDARD, "HDMI"),
        (0x1401, STANDARD, "DisplayPort"),
        (0x1402, STANDARD, "USB-C"),
        (0x1405, FAST, "HDMI"),
        (0x1406, FAST, "DisplayPort"),
        (0x1407, FAST, "USB-C"),
    ] {
        let other = if pid == FAST { STANDARD } else { FAST };
        let mut stand = crate::simulation::mock(false);
        stand.pid = pid;
        editor.0 = Some((stand, vec![]));
        editor.1 = None;
        let lights = editor.display_connections(pid).unwrap();
        assert!(
            lights.stand && !lights.picture && lights.input.is_none() && lights.display.is_none()
        );
        for picture in [false, true] {
            let mut values = vec![];
            if picture {
                values.push((Hdr, Panel::Enabled(false)));
            }
            editor.1 = Some(SpecialSession::Display(Session {
                pid,
                target: Endpoint::sample(product),
                values,
            }));
            let both = editor.display_connections(pid).unwrap();
            assert!(both.stand);
            assert_eq!(both.picture, picture);
            assert_eq!(both.input, Some(name));
            assert_eq!(
                both.display.as_deref(),
                Some(if cfg!(windows) {
                    "DISPLAY4"
                } else {
                    "card1-DP-1"
                })
            );
            let missing = editor.display_connections(other).unwrap();
            assert!(!missing.stand && !missing.picture && missing.input.is_none());
        }
        editor.0 = None;
        let panel = editor.display_connections(pid).unwrap();
        assert!(panel.picture && !panel.stand);
    }
}
