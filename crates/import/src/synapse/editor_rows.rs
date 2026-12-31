//! A .synapse4 export contains the editable macro rows, without the
//! expanded playback stream in the local database. Keep paired events,
//! loop boundaries, nested references and passive actions editable.
use super::*;
use xml::movement::{Canvas, sample_delay};

fn number(v: &Value) -> Result<f64> {
    let n = match v.as_str() {
        Some(s) => s.parse()?,
        None => v.as_f64().context("Missing number")?,
    };
    ensure!(n.is_finite(), "Invalid number");
    Ok(n)
}
pub(super) fn natural(v: &Value) -> Result<u32> {
    let n = number(v)?;
    ensure!(
        (0.0..=f64::from(u32::MAX)).contains(&n) && n.fract() == 0.,
        "Invalid whole number"
    );
    Ok(n as u32)
}
fn ms(v: &Value) -> Result<u32> {
    let n = number(v)? * 1000.;
    ensure!((0.0..=f64::from(u32::MAX)).contains(&n), "Invalid delay");
    Ok(n.round() as u32)
}
fn text(v: &Value) -> Result<String> {
    Ok(v.as_str()
        .filter(|s| !s.is_empty() && !s.contains('\0'))
        .context("Missing text")?
        .to_owned())
}
fn directions(v: &Value) -> Result<&'static [bool]> {
    if v.is_null() {
        return Ok(&[true, false]);
    }
    match natural(v)? {
        0 | 2 => Ok(&[true]),
        1 | 3 => Ok(&[false]),
        _ => bail!("Invalid press or release"),
    }
}
fn keyboard(row: &Value) -> Result<u8> {
    let k = &row["KeyEvent"];
    let state = k["State"].as_u64().unwrap_or_default();
    if let Some(code) = row["ScanCode"].as_i64().filter(|&n| n > 0)
        && let Ok(key) = scan(code, state & 2 != 0)
    {
        return Ok(key);
    }
    let code = u16::try_from(natural(&k["Makecode"])?)?;
    virtual_usage(code, state & 2 != 0, k["Type"] == "Numpad")
}

pub(super) fn virtual_usage(code: u16, extended: bool, numpad: bool) -> Result<u8> {
    if code == 13 && (numpad || extended) {
        return Ok(88);
    }
    if code == 17 && extended {
        return Ok(228);
    }
    if code == 18 && extended {
        return Ok(230);
    }
    xml::virtual_key(match code {
        256..=258 => code - 240,
        _ => code,
    })
}

// A local record also includes the editor's motion buffers. Keep the
// original row boundaries (including a wait at the end of a stroke) only
// when their sample count and timing match the playback stream. Positions
// always come from playback, never the importing computer's display size.
pub(super) fn motion_groups(steps: &[Step], rows: &Value) -> Option<Vec<Step>> {
    use crate::bindings::motion::{collect, parallel};
    if !steps.iter().any(|s| {
        matches!(
            s,
            Step::Cursor(..) | Step::Foreground(..) | Step::Offset(..)
        )
    }) {
        return None;
    }
    let mut source = rows
        .as_array()?
        .iter()
        .filter(|r| natural(&r["Type"]).ok() == Some(3));
    let mut grouped = Vec::new();
    let mut cursor = 0;
    while let Some(step) = steps.get(cursor) {
        if !matches!(
            step,
            Step::Cursor(..) | Step::Foreground(..) | Step::Offset(..)
        ) {
            grouped.push(step.clone());
            cursor += 1;
            continue;
        }
        let samples = source.next()?["MouseEvent"]["Buffer"].as_array()?;
        if samples.is_empty() || samples.len() > steps.len() - cursor {
            return None;
        }
        let begin = grouped.len();
        let mut remainder = 0.;
        for sample in samples {
            let position = steps.get(cursor)?;
            if !parallel(step, position) {
                return None;
            }
            grouped.push(position.clone());
            cursor += 1;
            sample_delay(number(&sample["time"]).ok()?, &mut remainder, &mut grouped).ok()?;
            if let Some(wait @ Step::Delay(_)) = grouped.last() {
                if steps.get(cursor) != Some(wait) {
                    return None;
                }
                cursor += 1;
            }
        }
        collect(&mut grouped, begin, true);
    }
    source.next().is_none().then_some(grouped)
}

pub(super) fn decode(
    name: &str,
    m: &Value,
    resolve: impl Fn(&str) -> Result<Step>,
) -> Result<Sequence> {
    use Step::*;
    let rows = m["macroEvents"].as_array().context("Missing editor rows")?;
    ensure!(rows.len() <= 100_000, "Too many editor rows");
    let profile = &m["macroEvents"][0]["recordProfile"];
    let layout = record_layout(m)?;
    // Synapse exports may interleave phases, including the two ends of
    // one gesture. Reassemble them in playback order before tracking held
    // buttons. Keep the original row index for diagnostics.
    let mut groups: [Vec<_>; 3] = Default::default();
    for (i, row) in rows.iter().enumerate() {
        if row["Type"] == "actionBar" && i == 0 {
            continue;
        }
        let section = if layout == Layout::Phased {
            natural(&row["phase"])
                .ok()
                .filter(|n| *n < 3)
                .with_context(|| format!("Row {} needs a Press, Hold or Release phase", i + 1))?
                as usize
        } else {
            0
        };
        groups[section].push((i, row));
    }
    let mut media = super::multimedia::Press::default();
    let mut mask = 0;
    let mut steps = Vec::new();
    let origin = serde_json::from_value::<[i32; 2]>(m["sourceOrigin"].clone()).unwrap_or_default();
    let canvas = std::cell::LazyCell::new(|| {
        if let Ok(screen) = serde_json::from_value::<[i32; 2]>(m["sourceScreen"].clone()) {
            Canvas {
                screen: screen
                    .iter()
                    .all(|n| (1..=131072).contains(n))
                    .then_some(screen),
                scale: m["sourceScale"]
                    .as_f64()
                    .filter(|s| (0.25..=8.0).contains(s))
                    .unwrap_or(1.),
            }
        } else {
            Canvas::local()
        }
    });
    for (rows, &(section, _)) in groups.into_iter().zip(engine_groups(layout)) {
        if let Some(phase) = section {
            steps.push(Part(phase));
        }
        for (i, row) in rows {
            let mut read = || -> Result<()> {
                match natural(&row["Type"])? {
                    0 => {
                        let n = &row["Number"];
                        steps.push(if n.is_object() {
                            RandomDelay(ms(&n["min"])?, ms(&n["max"])?)
                        } else {
                            Delay(ms(n)?)
                        });
                    }
                    1 => {
                        let key = &row["KeyEvent"];
                        let ext = natural(&key["State"]).unwrap_or_default() & 2 != 0;
                        let consumer =
                            if let Some(code) = row["ScanCode"].as_i64().filter(|&n| n > 0) {
                                super::multimedia::scan(code, ext)
                            } else {
                                super::multimedia::vk(natural(&key["Makecode"])?.try_into()?)
                            };
                        for &down in directions(&key["State"])? {
                            if let Some(code) = consumer {
                                steps.push(media.event(code, down)?);
                            } else {
                                let k = keyboard(row)?;
                                steps.push(if down { Down(k) } else { Up(k) });
                            }
                        }
                    }
                    2 => {
                        let event = &row["MouseEvent"];
                        let mut id = u8::try_from(natural(&event["MouseButton"])?)?;
                        if m["legacyWheel"] == true
                            && matches!(id, 6 | 7)
                            && event["State"].is_null()
                        {
                            id += 2;
                        }
                        match id {
                            0..=5 => {
                                for &down in directions(&event["State"])? {
                                    steps.push(if id == 5 {
                                        DoubleClick(down)
                                    } else {
                                        mouse(&mut mask, id, down)?
                                    });
                                }
                            }
                            6..=9 => {
                                if event["State"].is_null() || natural(&event["State"])? == 0 {
                                    steps.push(if id <= 7 {
                                        HorizontalWheel(id == 7)
                                    } else {
                                        Wheel(id == 8)
                                    });
                                }
                            }
                            _ => bail!("Unsupported mouse action"),
                        }
                    }
                    3 => {
                        let samples = row["MouseEvent"]["Buffer"]
                            .as_array()
                            .context("Missing movement data")?;
                        ensure!(!samples.is_empty(), "Empty movement data");
                        let mode = match &profile["mmtSetting"] {
                            Value::Null => 1,
                            v => u8::try_from(natural(v)?)?,
                        };
                        ensure!((1..=3).contains(&mode), "Unknown movement mode");
                        let start = steps.len();
                        let mut remainder = 0.;
                        for p in samples {
                            let mut x = number(&p["x"])?;
                            let mut y = number(&p["y"])?;
                            // Only desktop coordinates include the monitor's
                            // top-left corner. Cursor offsets and positions in
                            // the focused window already have their own origin.
                            if mode == 1 {
                                x -= f64::from(origin[0]);
                                y -= f64::from(origin[1]);
                            }
                            steps.push(canvas.decode(mode, x, y)?);
                            sample_delay(number(&p["time"])?, &mut remainder, &mut steps)?;
                        }
                        crate::bindings::motion::collect(&mut steps, start, true);
                    }
                    4 => steps.push(Text(text(&row["Text"])?)),
                    5 => steps.push(RunCommand(text(&row["TextCommand"])?)),
                    6 => steps.push(match natural(&row["LoopEvent"]["State"])? {
                        0 => LoopStart(natural(&row["Number"])?),
                        1 => LoopEnd,
                        _ => bail!("Invalid loop"),
                    }),
                    7 => {
                        steps.push(resolve(
                            row["guid"].as_str().context("Missing macro reference")?,
                        )?);
                    }
                    kind @ (8 | 11) => steps.push(super::review_switch(kind == 11, row.clone())?),
                    9 => {
                        media.idle()?;
                        super::multimedia::read(natural(&row["MIndex"])?, &mut steps)?;
                    }
                    10 => {
                        let website = match natural(&row["RadioIndex"])? {
                            0 => false,
                            1 => true,
                            _ => bail!("Unknown launch action"),
                        };
                        steps.push(Launch {
                            website,
                            target: text(&row[if website { "Content1" } else { "Content0" }])?,
                        });
                    }
                    _ => bail!("Unknown editor action"),
                }
                ensure!(steps.len() <= 100_000, "Too many actions");
                Ok(())
            };
            read().with_context(|| format!("Row {}", i + 1))?;
        }
    }
    media.idle()?;
    if m["playbackTiming"] == true && layout == Layout::Standard {
        steps = playback_timing(steps);
    }
    if layout == Layout::Sequence {
        steps = crate::bindings::parts::commands(&steps)?;
        if steps.is_empty() {
            steps.push(Part(MacroPart::Sequence));
        }
    }
    checked(name, steps)
}

// Only the requested Standard editor-row conversion gets compatibility
// pauses. Text expands to a clipboard action and a 500 ms wait in Synapse.
// Preserve adjacent authored waits as separate rows. A generated appEngine
// timeline, XML and native backups never go through this conversion.
fn playback_timing(steps: Vec<Step>) -> Vec<Step> {
    let mut out = Vec::with_capacity(steps.len());
    let mut run = 0;
    let mut remaining = steps.into_iter().peekable();
    while let Some(step) = remaining.next() {
        if matches!(step, Step::Text(_)) {
            out.push(step);
            out.push(Step::Delay(500));
            run = 0;
            continue;
        }
        run += 1;
        let pause = if remaining.peek().is_none() {
            (!matches!(step, Step::Delay(3..))
                && !matches!(&step,Step::Path(s) if s.samples.last().is_some_and(|p|p.wait>=3)))
            .then_some(20)
        } else if matches!(
            step,
            Step::Delay(_)
                | Step::RandomDelay(..)
                | Step::Path(_)
                | Step::Cursor(..)
                | Step::Foreground(..)
                | Step::Offset(..)
        ) {
            run = 0;
            None
        } else if run == 5 {
            run = 0;
            (!matches!(
                remaining.peek(),
                Some(Step::Delay(_) | Step::RandomDelay(..))
            ))
            .then_some(3)
        } else {
            None
        };
        out.push(step);
        if let Some(ms) = pause {
            out.push(Step::Delay(ms));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use Step::*;
    use serde_json::json;
    #[test]
    fn timing_only_affects_the_requested_playback_copy() {
        let s = vec![Down(4), Down(5), Down(6), Up(6), Up(5), Up(4)];
        assert_eq!(
            playback_timing(s),
            [
                Down(4),
                Down(5),
                Down(6),
                Up(6),
                Up(5),
                Delay(3),
                Up(4),
                Delay(20)
            ]
        );
        assert_eq!(playback_timing(vec![Delay(15)]), [Delay(15)]);
        assert_eq!(playback_timing(vec![Delay(1)]), [Delay(1), Delay(20)]);
    }
    #[test]
    fn compatibility_text_waits_once_per_action_without_retiming_generated_rows() -> Result<()> {
        let mut m = json!({"macroEvents":[
            {"Type":4,"Text":"First"},
            {"Type":4,"Text":"Second"},
            {"Type":1,"KeyEvent":{"Makecode":13}},
            {"Type":0,"Number":0.025}
        ]});
        let read = |m: &Value| from_engine("Text", m, &[]).map(|seq| seq.steps);
        assert_eq!(
            read(&m)?,
            [
                Text("First".into()),
                Text("Second".into()),
                Down(40),
                Up(40),
                Delay(25),
            ]
        );
        m["playbackTiming"] = json!(true);
        assert_eq!(
            read(&m)?,
            [
                Text("First".into()),
                Delay(500),
                Text("Second".into()),
                Delay(500),
                Down(40),
                Up(40),
                Delay(25),
            ]
        );
        m["appEngine"] = json!({"events":[
            {"type":"clipboard","id":"text","text":"First"},
            {"type":"delay","ms":500},
            {"type":"delay","ms":25},
            {"type":"clipboard","id":"text","text":"Second"},
            {"type":"delay","ms":500}
        ]});
        assert_eq!(
            read(&m)?,
            [
                Text("First".into()),
                Delay(500),
                Delay(25),
                Text("Second".into()),
                Delay(500),
            ]
        );
        assert_eq!(
            playback_timing(vec![Text("A".into()), Delay(25)]),
            [Text("A".into()), Delay(500), Delay(25)]
        );
        assert_eq!(
            playback_timing(vec![Text("B".into())]),
            [Text("B".into()), Delay(500)]
        );
        Ok(())
    }
    #[test]
    fn raw_editor_preserves_repeats_right_keys_and_passive_actions() -> Result<()> {
        let mut m = json!({"macroEvents":[{"Type":"actionBar","recordProfile":{}},
            {"Type":6,"Number":"2","LoopEvent":{"State":0}},
            {"Type":1,"KeyEvent":{"Makecode":17,"State":2}},
            {"Type":2,"MouseEvent":{"MouseButton":6,"State":null}},
            {"Type":0,"Number":{"min":"0.15","max":0.85}},
            {"Type":1,"KeyEvent":{"Makecode":17,"State":3}},
            {"Type":6,"LoopEvent":{"State":1}},
            {"Type":5,"TextCommand":"ignored"},{"Type":4,"Text":"hello"}
        ]});
        let seq = from_engine("test", &m, &[])?;
        assert_eq!(
            seq.steps,
            [
                LoopStart(2),
                Down(228),
                HorizontalWheel(false),
                RandomDelay(150, 850),
                Up(228),
                LoopEnd,
                RunCommand("ignored".into()),
                Text("hello".into())
            ]
        );
        m["legacyWheel"] = json!(true);
        assert_eq!(from_engine("test", &m, &[])?.steps[2], Wheel(true));
        Ok(())
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;
    use Step::*;
    use serde_json::json;
    #[test]
    fn engine_reuses_motion_boundaries_but_never_trusts_unmatched_editor_waits() {
        let samples = json!([{"Type":3,"MouseEvent":{"Buffer":[{"time":1.4},{"time":2}]}},
                           {"Type":3,"MouseEvent":{"Buffer":[{"time":"3"},{"time":0}]}}]);
        let original = vec![
            Down(4),
            Cursor(1, 2),
            Delay(1),
            Cursor(3, 4),
            Delay(2),
            Cursor(5, 6),
            Delay(3),
            Cursor(7, 8),
            Up(4),
        ];
        let grouped = motion_groups(&original, &samples).unwrap();
        let [Down(4), Path(one), Path(two), Up(4)] = grouped.as_slice() else {
            panic!("lost stroke boundary")
        };
        assert_eq!(
            one.events().chain(two.events()).collect::<Vec<_>>(),
            original[1..8]
        );
        assert_eq!(one.samples[1].wait, 2);
        let mut stale = samples.clone();
        stale[0]["MouseEvent"]["Buffer"][1]["time"] = json!(3);
        assert!(motion_groups(&original, &stale).is_none());
        assert!(motion_groups(&original, &json!([])).is_none());
        assert!(motion_groups(&original[..5], &samples).is_none());
    }
}
