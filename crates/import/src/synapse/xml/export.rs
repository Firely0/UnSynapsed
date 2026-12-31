//! One Synapse 4 document per macro. Stage the entire dependency closure in
//! a private directory and re-parse it before exposing any files to the user.
use super::{Canvas, Sequence, Step, parse_at, resolve, virtual_key};
mod standalone;
use crate::model::folders::Folders;
use anyhow::{Context, Result, bail, ensure};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::Write as _,
    path::{Path, PathBuf},
};

fn guid() -> Result<String> {
    let mut b = [0; 16];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| anyhow::anyhow!("Could not create a macro identifier"))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let mut s = String::with_capacity(36);
    for (i, byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        write!(&mut s, "{byte:02x}")?;
    }
    Ok(s)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\r', "&#13;")
}

fn keycode(key: u8) -> Result<u16> {
    // The XML editor uses browser keyCode plus three codes for right modifiers.
    // A numpad Enter loses its location when reimported. Never substitute Return.
    match key {
        228 => Ok(285),
        229 => Ok(310),
        230 => Ok(312),
        231 => bail!("Right Windows has no distinct XML editor key"),
        _ => (1..=255)
            .find(|&v| virtual_key(v).ok() == Some(key))
            .context("No matching Synapse XML key"),
    }
}
fn mouse_event(id: u32, down: bool) -> String {
    format!(
        "<Type>2</Type><MouseEvent><MouseButton>{id}</MouseButton><State>{}</State></MouseEvent>",
        u8::from(!down)
    )
}
struct Document<'a> {
    ids: &'a BTreeMap<&'a str, (usize, String)>,
    canvas: Canvas,
    mask: u8,
    mode: u8,
}
impl Document<'_> {
    fn movement_mode(&mut self, mode: u8) -> Result<()> {
        ensure!(
            self.mode == 0 || self.mode == mode,
            "XML only supports one mouse movement mode per macro"
        );
        self.mode = mode;
        Ok(())
    }
    fn path(&mut self, p: &crate::bindings::motion::Stroke) -> Result<String> {
        use crate::bindings::motion::Space;
        p.validate()?;
        self.movement_mode(match p.space {
            Space::Screen => 1,
            Space::Window => 2,
            Space::Start => 3,
        })?;
        let n = p.duration();
        let mut s = format!(
            "<Type>3</Type><Number>{}.{:03}</Number><MouseEvent>",
            n / 1000,
            n % 1000
        );
        for point in &p.samples {
            let [x, y] = if p.space == Space::Start {
                [
                    f64::from(point.x) * self.canvas.scale,
                    f64::from(point.y) * self.canvas.scale,
                ]
            } else {
                self.canvas
                    .pixels(point.x.try_into()?, point.y.try_into()?)?
            };
            write!(
                &mut s,
                "<Buffer><time>{}</time><x>{x}</x><y>{y}</y></Buffer>",
                point.wait
            )?;
        }
        s.push_str("</MouseEvent>");
        Ok(s)
    }
    fn movement(&mut self, mode: u8, [x, y]: [f64; 2]) -> Result<String> {
        self.movement_mode(mode)?;
        Ok(format!(
            "<Type>3</Type><Number>0.000</Number><MouseEvent><Buffer><time>0</time><x>{x}</x><y>{y}</y></Buffer></MouseEvent>"
        ))
    }
    fn row(&mut self, step: &Step) -> Result<String> {
        Ok(match *step {
            Step::Down(k) | Step::Up(k) => format!(
                "<Type>1</Type><KeyEvent><Makecode>{}</Makecode><State>{}</State></KeyEvent>",
                keycode(k)?,
                u8::from(matches!(step, Step::Up(_)))
            ),
            Step::Buttons(mask) => {
                let changed = self.mask ^ mask;
                ensure!(
                    mask < 32 && changed.count_ones() == 1,
                    "A mouse row must change exactly one button"
                );
                self.mask = mask;
                mouse_event(changed.trailing_zeros(), mask & changed != 0)
            }
            Step::DoubleClick(down) => mouse_event(5, down),
            Step::HorizontalWheel(right) => mouse_event(if right { 7 } else { 6 }, true),
            Step::Wheel(up) => mouse_event(if up { 8 } else { 9 }, true),
            Step::Delay(ms) => format!(
                "<Type>0</Type><Number>{}.{:03}</Number>",
                ms / 1000,
                ms % 1000
            ),
            Step::Cursor(x, y) => self.movement(1, self.canvas.pixels(x, y)?)?,
            Step::Foreground(x, y) => self.movement(2, self.canvas.pixels(x, y)?)?,
            Step::Offset(x, y) => self.movement(
                3,
                [
                    f64::from(x) * self.canvas.scale,
                    f64::from(y) * self.canvas.scale,
                ],
            )?,
            Step::Path(ref p) => self.path(p)?,
            Step::Text(ref s) => format!("<Type>4</Type><Text>{}</Text>", escape(s)),
            Step::RunCommand(ref s) => {
                format!("<Type>5</Type><TextCommand>{}</TextCommand>", escape(s))
            }
            Step::Launch {
                website,
                ref target,
            } => {
                let (i, target) = (u8::from(website), escape(target));
                let (a, b) = if website {
                    ("", target.as_str())
                } else {
                    (target.as_str(), "")
                };
                format!(
                    "<Type>10</Type><RadioIndex>{i}</RadioIndex><Content0>{a}</Content0><Content1>{b}</Content1>"
                )
            }
            Step::LoopStart(passes) => format!(
                "<Type>6</Type><Number>{passes}</Number><LoopEvent><State>0</State></LoopEvent>"
            ),
            Step::LoopEnd => {
                "<Type>6</Type><Number>0</Number><LoopEvent><State>1</State></LoopEvent>".into()
            }
            Step::Macro(ref name) => {
                let (index, guid) = self
                    .ids
                    .get(name.as_str())
                    .context("Missing nested macro")?;
                format!("<Type>7</Type><MPIndex>{index}</MPIndex><guid>{guid}</guid>")
            }
            Step::MouseDelta(..) => bail!("Use JSON to keep mouse deltas in device counts."),
            Step::RandomDelay(..) => bail!("Synapse XML import loses randomized delays"),
            Step::Part(_) => bail!("Synapse XML import loses sequence or phased boundaries"),
            Step::Switch(_) => bail!(
                "Use JSON to keep device and lighting targets. XML stores only list positions."
            ),
            Step::Media(_) | Step::Audio(_) => {
                let index = super::super::multimedia::index(step)?;
                format!("<Type>9</Type><Multimedia><MIndex>{index}</MIndex></Multimedia>")
            }
            Step::LegacyMacro(_) | Step::MouseEdge(..) | Step::UnassignedMouse(_) => {
                bail!("Complete the unfinished action before exporting")
            }
        })
    }
    fn render(mut self, seq: &Sequence, id: &str, delay_mode: u8) -> Result<String> {
        let mut body = String::new();
        let mut events = seq.steps.iter().enumerate();
        while let Some((i, step)) = events.next() {
            if matches!(step, Step::Media(_)) {
                ensure!(
                    matches!(events.next(), Some((_, Step::Media(0)))),
                    "{} · row {} · XML requires an immediate media key release. Use JSON to keep the timing.",
                    seq.name,
                    i + 1
                );
            }
            let row = self
                .row(step)
                .with_context(|| format!("{} · row {}", seq.name, i + 1))?;
            write!(&mut body, "<MacroEvent>{row}</MacroEvent>")?;
        }
        let mode = self.mode;
        let label = ["none", "absolute", "foreground", "relative"][usize::from(mode)];
        let name = escape(&seq.name);
        Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Macro><Name>{name}</Name><MacroEvents><MacroEvent><Type>actionBar</Type><recordProfile><mmtSetting>{mode}</mmtSetting></recordProfile></MacroEvent>{body}</MacroEvents><DelaySetting>{delay_mode}</DelaySetting><Guid>{id}</Guid><Version>4</Version><MouseMoveType>{label}</MouseMoveType></Macro>\n"
        ))
    }
}
pub fn write(dir: &Path, macros: &[Sequence], folders: &Folders) -> Result<PathBuf> {
    write_at(dir, macros, Canvas::local(), folders)
        .map_err(|e| anyhow::anyhow!("{e:#}. Use JSON to keep all editor data."))
}

fn write_at(dir: &Path, macros: &[Sequence], canvas: Canvas, folders: &Folders) -> Result<PathBuf> {
    let out = tempfile::Builder::new()
        .prefix("macros-xml-")
        .tempdir_in(dir)?;
    render(macros, canvas, folders, |i, m, xml| {
        let stem: String = m
            .name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || " -_()".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = out.path().join(format!("{:04} - {stem}.xml", i + 1));
        let mut file = std::fs::File::create_new(path)?;
        file.write_all(xml.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })?;
    Ok(out.keep())
}

/// Resolve only the calls, retaining authored loop counts and motion
/// buffers. Render and import the proposed documents before the user can
/// choose to write them. Never invoke any action to compare two drafts.
pub fn standalone(
    macros: &[Sequence],
    folders: &Folders,
    current: Option<&str>,
) -> Result<Vec<Sequence>> {
    let mut flat = standalone::build(macros)?;
    if let Some(name) = current {
        flat.retain(|m| m.name == name);
        ensure!(flat.len() == 1, "Select a macro");
    }
    render(&flat, Canvas::local(), folders, |_, _, _| Ok(()))?;
    Ok(flat)
}

fn render(
    macros: &[Sequence],
    canvas: Canvas,
    folders: &Folders,
    mut stage: impl FnMut(usize, &Sequence, &str) -> Result<()>,
) -> Result<()> {
    ensure!(
        (1..=4096).contains(&macros.len()),
        "Export 1–4096 macros at a time"
    );
    let group = Sequence::dependency_order(macros, macros)?;
    ensure!(group.len() == macros.len(), "Duplicate macro names");
    let mut ids = BTreeMap::new();
    for (i, m) in group.iter().enumerate() {
        m.validate_structure()?;
        ensure!(
            ids.insert(m.name.as_str(), (i, guid()?)).is_none(),
            "Duplicate XML macro name “{}”",
            m.name
        );
    }
    let mut check = vec![];
    for (i, m) in group.iter().enumerate() {
        let xml = Document {
            ids: &ids,
            canvas,
            mask: 0,
            mode: 0,
        }
        .render(m, &ids[m.name.as_str()].1, folders.delay_mode(&m.name))?;
        ensure!(
            xml.len() <= 32 * 1024 * 1024,
            "XML for {} exceeds 32 MiB",
            m.name
        );
        check.extend(parse_at(xml.as_bytes(), || canvas)?);
        stage(i, m, &xml)?;
    }
    ensure!(
        check
            .iter()
            .all(|r| folders.delay_mode(&r.name) == r.delay_mode)
            && resolve(check)?.iter().eq(group),
        "XML did not preserve every event"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn canvas() -> Canvas {
        Canvas {
            screen: Some([1920, 1080]),
            scale: 1.25,
        }
    }
    #[test]
    fn xml_folder_moves_recording_mode_with_the_conflict_resolved_name() -> Result<()> {
        use crate::{
            model::Library,
            synapse::{merge_preview, read_group},
        };
        let one = Sequence {
            name: "Test".into(),
            steps: vec![Step::Delay(175)],
        };
        let mut folders = Folders::default();
        folders.set_delay_mode("Test", 2);
        let dir = tempfile::tempdir()?;
        let path = write_at(dir.path(), std::slice::from_ref(&one), canvas(), &folders)?;
        let mut before = Library::default();
        before.macros.push(Sequence {
            name: "Test".into(),
            steps: vec![Step::Delay(250)],
        });
        before.folders.set_delay_mode("Test", 3);
        let (mut lib, _) = merge_preview(&before, read_group(std::slice::from_ref(&path))?)?;
        assert_eq!(lib.macros.len(), 2);
        assert_eq!(lib.folders.delay_mode("Test"), 3);
        let new = lib.macros[1].name.clone();
        assert_eq!(lib.folders.delay_mode(&new), 2);
        lib.folders.set_delay_mode(&new, 1);
        assert_eq!(merge_preview(&lib, read_group(&[path])?)?.0, lib);
        Ok(())
    }
    #[test]
    fn native_xml_round_trip_keeps_nested_names_loops_keys_and_passive_text() -> Result<()> {
        let child = Sequence {
            name: "Child / < & Ω".into(),
            steps: vec![
                Step::LoopStart(2),
                Step::Down(228),
                Step::Down(4),
                Step::Delay(93),
                Step::Up(4),
                Step::Up(228),
                Step::Buttons(2),
                Step::Buttons(6),
                Step::Buttons(4),
                Step::Buttons(0),
                Step::DoubleClick(true),
                Step::DoubleClick(false),
                Step::Wheel(false),
                Step::HorizontalWheel(true),
                Step::LoopEnd,
                Step::Text(" <Name>&\r\n ".into()),
                Step::RunCommand("inert & <text>".into()),
                Step::Launch {
                    website: true,
                    target: "https://example.invalid/?a=1&b=2".into(),
                },
            ],
        };
        let parent = Sequence {
            name: "Parent".into(),
            steps: vec![Step::Macro(child.name.clone())],
        };
        let dir = tempfile::tempdir()?;
        let path = write_at(
            dir.path(),
            &[parent.clone(), child.clone()],
            canvas(),
            &Folders::default(),
        )?;
        assert_eq!(crate::synapse::read(&[path])?, [child, parent]);
        Ok(())
    }
    #[test]
    fn grouped_motion_stays_a_single_xml_buffer_with_all_of_its_timing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for step in [
            Step::Cursor(1155, 0),
            Step::Foreground(38387, 54209),
            Step::Offset(-89, 12),
        ] {
            let mut steps = vec![step.clone(), Step::Delay(15), step, Step::Delay(37)];
            crate::bindings::motion::collect(&mut steps, 0, true);
            steps.push(Step::Delay(87));
            let m = Sequence {
                name: "Draw".into(),
                steps,
            };
            let path = write_at(
                dir.path(),
                std::slice::from_ref(&m),
                canvas(),
                &Folders::default(),
            )?;
            let xml = std::fs::read_to_string(path.join("0001 - Draw.xml"))?;
            assert_eq!(xml.matches("<Type>3</Type>").count(), 1);
            assert_eq!(xml.matches("<Buffer>").count(), 2);
            assert_eq!(resolve(parse_at(xml.as_bytes(), canvas)?)?, [m]);
        }
        Ok(())
    }
    #[test]
    fn a_second_screen_gesture_round_trips_to_a_different_display_and_scale() -> Result<()> {
        use serde_json::json;
        for (mode, x, y) in [(1, -1920, -100), (3, -30, 15)] {
            let record = json!({
                "sourceScreen":[1920,1080], "sourceScale":1.5, "sourceOrigin":[-1920,-100],
                "macroEvents":[
                    {"Type":"actionBar","recordProfile":{"mmtSetting":mode}},
                    {"Type":3,"MouseEvent":{"Buffer":[
                        {"x":x,"y":y,"time":15},{"x":x+960,"y":y+540,"time":37}
                    ]}}
                ]
            });
            let m = crate::synapse::from_engine("Stroke", &record, &[])?;
            let target = Canvas {
                screen: Some([2560, 1440]),
                scale: 2.,
            };
            render(&[m], target, &Folders::default(), |_, seq, xml| {
                assert!(xml.contains(if mode == 1 {
                    "<x>0</x><y>0</y>"
                } else {
                    "<x>-40</x><y>20</y>"
                }));
                assert_eq!(
                    resolve(parse_at(xml.as_bytes(), || target)?)?,
                    std::slice::from_ref(seq)
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn movement_modes_round_trip_without_losing_precision() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for step in [
            Step::Cursor(65535, 0),
            Step::Foreground(10537, 44444),
            Step::Offset(-87, 678),
        ] {
            let m = Sequence {
                name: "Position".into(),
                steps: vec![step, Step::Delay(1234)],
            };
            let path = write_at(
                dir.path(),
                std::slice::from_ref(&m),
                canvas(),
                &Folders::default(),
            )?;
            let bytes = std::fs::read(path.join("0001 - Position.xml"))?;
            assert_eq!(resolve(parse_at(&bytes, canvas)?)?, [m]);
        }
        Ok(())
    }
    #[test]
    fn multimedia_xml_includes_zero_and_splits_consumer_presses_only() -> Result<()> {
        use crate::catalog::levels::MicAction;
        use Step::{Audio, Media};
        let dir = tempfile::tempdir()?;
        let m = Sequence {
            name: "Media".into(),
            steps: vec![
                Media(0xea),
                Media(0),
                Media(0xe9),
                Media(0),
                Media(0xe2),
                Media(0),
                Audio(MicAction::Up),
                Audio(MicAction::Down),
                Audio(MicAction::Toggle),
                Audio(MicAction::ToggleAll),
                Media(0xcd),
                Media(0),
                Media(0xb6),
                Media(0),
                Media(0xb5),
                Media(0),
            ],
        };
        assert!(m.expanded_steps().is_err());
        let path = write_at(
            dir.path(),
            std::slice::from_ref(&m),
            canvas(),
            &Folders::default(),
        )?;
        let bytes = std::fs::read(path.join("0001 - Media.xml"))?;
        let xml = std::str::from_utf8(&bytes)?;
        for i in 0..10 {
            assert_eq!(
                xml.matches(&format!("<Type>9</Type><Multimedia><MIndex>{i}</MIndex>"))
                    .count(),
                1
            );
        }
        assert_eq!(
            serde_json::from_str::<Sequence>(&serde_json::to_string(&m)?)?,
            m
        );
        assert_eq!(resolve(parse_at(&bytes, canvas)?)?, [m]);
        for unknown in ["", "10", "-1"] {
            let bad = xml.replace("<MIndex>0</MIndex>", &format!("<MIndex>{unknown}</MIndex>"));
            assert!(parse_at(bad.as_bytes(), canvas).is_err());
        }
        Ok(())
    }
    #[test]
    fn lossy_or_incomplete_conversions_leave_no_partial_directory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for steps in [
            vec![Step::Media(1)],
            vec![Step::Media(0xe2), Step::Delay(25), Step::Media(0)],
            vec![Step::Media(0xb7), Step::Media(0)],
            vec![Step::RandomDelay(2, 3)],
            vec![Step::Cursor(0, 0), Step::Offset(1, 2)],
            vec![Step::Buttons(3), Step::Buttons(0)],
            vec![Step::Macro("missing".into())],
        ] {
            let one = Sequence {
                name: "First".into(),
                steps: vec![Step::Delay(123)],
            };
            let two = Sequence {
                name: "Second".into(),
                steps,
            };
            assert!(write_at(dir.path(), &[one, two], canvas(), &Folders::default()).is_err());
            assert_eq!(dir.path().read_dir()?.count(), 0);
        }
        Ok(())
    }
}
