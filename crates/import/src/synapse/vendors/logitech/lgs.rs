//! Gaming Software XML profiles, including saved onboard (.dat) profiles.
//! Examples: github.com/MarkJerde/Logitech-G13-Profiles/tree/master/WindowsProfiles
//! and github.com/Metallicow/Logitech-Gaming-Keyboard-Profiles/tree/master/G11.
//! LGS 9.02.22 cMultiKeyMacroType::fromXml confirms the extra1/extra2
//! buttons, movement flags, and directions. cGamePanelProfileMigration
//! uses the older keyname and playmode fields.
use super::{Batch, Timeline};
use crate::bindings::{Step, keycodes::keyboard_usage};
use anyhow::{Context, Result, bail, ensure};
use roxmltree::{Document, Node, ParsingOptions};

pub(super) fn document(name: &str, text: &str, batch: &mut Batch) -> Result<bool> {
    let gamepanel = std::path::Path::new(name)
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("lgp"));
    // Legacy profiles can contain just assignments or mouse movements,
    // with no keyboard event or keyname attribute at all.
    let old_style = gamepanel
        || (text.contains("revision") && (text.contains("multikey") || text.contains("singlekey")));
    if !old_style && !text.contains("logitech.com/Cassandra/") {
        return Ok(false);
    }
    let doc = Document::parse_with_options(
        text,
        ParsingOptions {
            nodes_limit: 300_000,
            ..Default::default()
        },
    )
    .context("Invalid Logitech profile XML")?;
    let root = doc.root_element();
    let cassandra = root.tag_name().namespace().is_some_and(logitech);
    match root.tag_name().name() {
        "profiles" | "obprofiles" | "profile" => {
            let onboard = root.tag_name().name() == "obprofiles";
            let (container, record) = if onboard {
                ("buttons", "button")
            } else {
                ("macros", "macro")
            };
            let mut found = cassandra
                || (gamepanel
                    && root.has_tag_name("profiles")
                    && root.first_element_child().is_none());
            for profile in std::iter::once(root)
                .chain(root.children())
                .filter(|n| n.tag_name().name() == "profile")
            {
                // Original G15 .lgp (1.02) files had no revision. Later
                // 3.01 GamePanel profiles record it alongside the GUID.
                let legacy = !cassandra
                    && profile.tag_name().namespace().is_none()
                    && profile.has_attribute("guid")
                    && (gamepanel || profile.has_attribute("revision"));
                if !cassandra && !legacy {
                    continue;
                }
                // A stock .lgp with an empty macro list is still part of
                // the library. Don't send it to the Synapse XML fallback.
                found |= legacy && gamepanel;
                for group in profile
                    .children()
                    .filter(|n| n.tag_name().name() == container)
                {
                    for item in group.children().filter(|n| n.tag_name().name() == record) {
                        if legacy
                            && !matches!(item.attribute("type"), Some("singlekey" | "multikey"))
                        {
                            continue;
                        }
                        found = true;
                        read(item, batch, legacy, onboard)?;
                    }
                }
            }
            Ok(found)
        }
        // Individual commands exported without the surrounding profile
        // still carry Logitech's namespace on their action.
        "macros" | "macro" => {
            let mut found = false;
            for item in std::iter::once(root)
                .chain(root.children())
                .filter(|n| n.tag_name().name() == "macro")
            {
                if item
                    .children()
                    .any(|n| n.tag_name().namespace().is_some_and(logitech))
                {
                    read(item, batch, false, false)?;
                    found = true;
                }
            }
            Ok(found)
        }
        _ => Ok(false),
    }
}

fn logitech(namespace: &str) -> bool {
    namespace.starts_with("http://www.logitech.com/Cassandra/")
        || namespace.starts_with("https://www.logitech.com/Cassandra/")
}

fn read(item: Node<'_, '_>, batch: &mut Batch, legacy: bool, onboard: bool) -> Result<()> {
    if matches!(item.attribute("hidden"), Some("true" | "1")) {
        return Ok(());
    }
    let first = item.first_element_child();
    // LGS includes ordinary button defaults alongside the user's macros.
    // "original" alone isn't enough to skip a record; a recorded multikey
    // sequence or custom shortcut can also carry that flag.
    if (onboard || item.attribute("original") == Some("true"))
        && first.is_some_and(|action| match action.tag_name().name() {
            "mousefunction" | "media" | "function" | "hotkeys" => true,
            "keystroke" => !action.children().any(|n| n.tag_name().name() == "modifier"),
            _ => false,
        })
        && !item.has_attribute("repeatmode")
    {
        return Ok(());
    }

    batch.record(item.attribute("name").unwrap_or_default(), |out| {
        if legacy {
            legacy_events(out, item)?;
        } else {
            let body = one(item)?;
            match body.tag_name().name() {
                "multikey" => {
                    for event in body.children().filter(Node::is_element) {
                        event_row(out, event)?;
                    }
                }
                "keystroke" => chord(out, body, false)?,
                "textblock" => text_block(out, one(body)?)?,
                "mousefunction" => mouse_task(out, task(body)?)?,
                "media" => out.media_tap(task(body)?)?,
                "function" => match task(body)? {
                    "calculator" => out.media_tap("CALCULATOR")?,
                    "email" => out.media_tap("MAIL")?,
                    _ => bail!("unsupported system command"),
                },
                "hotkeys" => hotkey(out, task(body)?)?,
                "shortcut" => {
                    let start = one(body)?;
                    ensure!(start.tag_name().name() == "start", "invalid shortcut");
                    if start.attribute("workingdir").is_some_and(|s| !s.is_empty()) {
                        out.notes
                            .insert("The shortcut’s working directory does not transfer.");
                    }
                    out.launch(attr(start, "url")?)?;
                }
                _ => bail!("unsupported Gaming Software command"),
            }
        }
        ensure!(!out.steps.is_empty(), "empty macro");
        match item.attribute(if legacy { "playmode" } else { "repeatmode" }) {
            None | Some("none" | "oneshot") => return Ok(()),
            Some("toggle") => out.toggle(),
            Some("pressed" | "repeat") => {
                out.notes.insert(
                    "Choose “Play while assigned key is pressed” when assigning this macro.",
                );
            }
            _ => bail!("unknown repeat mode"),
        }
        if let Some(value) = item.attribute("repeatdelay") {
            out.push(Step::Delay(value.parse().context("invalid repeat delay")?))?;
        }
        Ok(())
    })
}

fn attr<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name).context("missing command attribute")
}

fn one<'a, 'd>(node: Node<'a, 'd>) -> Result<Node<'a, 'd>> {
    let mut children = node.children().filter(Node::is_element);
    let child = children.next().context("missing command")?;
    ensure!(children.next().is_none(), "unexpected extra command");
    Ok(child)
}

fn task<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    let action = one(node)?;
    ensure!(action.tag_name().name() == "do", "unknown command");
    attr(action, "task")
}

fn key(value: &str) -> Result<u8> {
    ensure!(value.len() <= 32, "invalid key name");
    let name = match value {
        "LCTRL" => "LEFTCTRL",
        "LSHIFT" => "LEFTSHIFT",
        "LALT" => "LEFTALT",
        "LGUI" => "LEFTGUI",
        "RCTRL" => "RIGHTCTRL",
        "RSHIFT" => "RIGHTSHIFT",
        "RALT" => "RIGHTALT",
        "RGUI" => "RIGHTGUI",
        "SECFN" => bail!("the Mac Fn key has no portable keyboard equivalent"),
        "APPKEY" => "APPLICATION",
        "NON_US_SLASH" => "NON_US_BACKSLASH",
        "HASH" => "NON_US_POUND",
        "LBRACKET" => "OPEN_BRACKET",
        "RBRACKET" => "CLOSE_BRACKET",
        "CAPSLOCK" => "CAPS_LOCK",
        "PRINTSCREEN" => "PRINT_SCREEN",
        "SCROLLLOCK" => "SCROLL_LOCK",
        "PAGEUP" => "PAGE_UP",
        "PAGEDOWN" => "PAGE_DOWN",
        "NUMLOCK" => "NUMPAD_NUM_LOCK",
        "NUMSLASH" => "NUMPAD_SLASH",
        "NUMSTAR" => "NUMPAD_ASTERISK",
        "NUMMINUS" => "NUMPAD_DASH",
        "NUMPLUS" => "NUMPAD_PLUS",
        "NUMENTER" => "NUMPAD_ENTER",
        "NUMPERIOD" => "NUMPAD_PERIOD",
        k if k.len() == 4 && k.starts_with("NUM") && k.as_bytes()[3].is_ascii_digit() => {
            return keyboard_usage(&format!("KEY_NUMPAD_{}", &k[3..]));
        }
        other => other,
    };
    keyboard_usage(&format!("KEY_{name}"))
        .with_context(|| format!("unknown Gaming Software key “{value}”"))
}

fn legacy_key(out: &mut Timeline, value: &str) -> Result<u8> {
    // GamePanel's old LGP files pair PLUS with MINUS and distinguish
    // NUMPLUS/NUMMINUS. LGS names the same US =/+ position EQUAL.
    if value == "PLUS" {
        out.notes
            .insert("Check the =/+ key on your keyboard layout. The old profile calls it PLUS.");
        key("EQUAL")
    } else {
        key(value)
    }
}

fn chord(out: &mut Timeline, body: Node<'_, '_>, legacy: bool) -> Result<()> {
    let mut modifiers = Vec::new();
    let mut main = None;
    for row in body.children().filter(Node::is_element) {
        let (kind, name) = if legacy {
            ensure!(row.tag_name().name() == "event", "unknown key event");
            (attr(row, "type")?, attr(row, "keyname")?)
        } else {
            (row.tag_name().name(), attr(row, "value")?)
        };
        match kind {
            "modifier" if modifiers.len() < 8 => modifiers.push(key(name)?),
            "key" if main.is_none() => main = Some(name),
            _ => bail!("unexpected key combination"),
        }
    }
    let name = main.context("missing main key")?;
    if modifiers.is_empty() && media_key(name) {
        out.media_tap(name)
    } else {
        let key = if legacy {
            legacy_key(out, name)?
        } else {
            key(name)?
        };
        out.chord(key, &modifiers)
    }
}

fn media_key(name: &str) -> bool {
    matches!(name, "MAIL" | "CALCULATOR")
        || name.starts_with("MEDIA_")
        || name.starts_with("VOLUME_")
}

fn button(name: &str) -> Result<u8> {
    Ok(match name {
        "left" => 0,
        "right" => 1,
        "middle" => 2,
        "extra1" | "back" => 3,
        "extra2" | "forward" => 4,
        _ => bail!("unknown mouse button"),
    })
}

fn event_row(out: &mut Timeline, row: Node<'_, '_>) -> Result<()> {
    ensure!(
        row.first_element_child().is_none(),
        "unexpected nested command"
    );
    let down = || match row.attribute("direction") {
        Some("down") => Ok(true),
        Some("up") => Ok(false),
        _ => bail!("unknown event direction"),
    };
    match row.tag_name().name() {
        "key" => {
            let name = attr(row, "value")?;
            if media_key(name) {
                out.media(name, down()?)
            } else {
                out.key(key(name)?, down()?)
            }
        }
        "delay" => out.push(Step::Delay(
            attr(row, "milliseconds")?
                .parse()
                .context("invalid delay")?,
        )),
        "mousebutton" => out.button(button(attr(row, "button")?)?, down()?),
        "mousemove"
            if row.attribute("relative") == Some("true")
                && row.attribute("virtual") != Some("true") =>
        {
            relative(out, attr(row, "x")?, attr(row, "y")?)
        }
        "mousewheel" => {
            let delta: i32 = attr(row, "delta")?
                .parse()
                .context("invalid scroll delta")?;
            ensure!(
                (1..=1_000).contains(&delta.unsigned_abs()),
                "invalid scroll delta"
            );
            for _ in 0..delta.unsigned_abs() {
                out.push(Step::Wheel(delta > 0))?;
            }
            Ok(())
        }
        _ => bail!("unsupported Gaming Software event"),
    }
}

// Logitech moves by a delta. UnSynapsed measures from the position at
// playback start, so the second move must include the first one.
fn relative(out: &mut Timeline, dx: &str, dy: &str) -> Result<()> {
    let (x, y) = out
        .steps
        .iter()
        .rev()
        .find_map(|step| match step {
            Step::Offset(x, y) => Some((*x, *y)),
            _ => None,
        })
        .unwrap_or_default();
    let add = |value: i32, delta: &str| -> Result<i32> {
        value
            .checked_add(delta.parse().context("invalid mouse movement")?)
            .context("mouse movement overflow")
    };
    out.push(Step::Offset(add(x, dx)?, add(y, dy)?))
}

// Older G-series XML predates the Cassandra namespaces.
fn legacy_events(out: &mut Timeline, item: Node<'_, '_>) -> Result<()> {
    if item.attribute("type") == Some("singlekey") {
        return chord(out, item, true);
    }
    for event in item.children().filter(Node::is_element) {
        ensure!(event.tag_name().name() == "event", "invalid legacy event");
        match attr(event, "type")? {
            kind @ ("keydown" | "keyup") => {
                let key = legacy_key(out, attr(event, "keyname")?)?;
                out.key(key, kind == "keydown")?
            }
            kind @ ("mousedown" | "mouseup") => {
                out.button(button(attr(event, "mousebutton")?)?, kind == "mousedown")?
            }
            "mousemove" if event.attribute("coordinate") == Some("relative") => {
                relative(out, attr(event, "dx")?, attr(event, "dy")?)?
            }
            "delay" => out.push(Step::Delay(
                attr(event, "delay")?.parse().context("invalid delay")?,
            ))?,
            _ => bail!("unsupported legacy event"),
        }
    }
    Ok(())
}

fn hotkey(out: &mut Timeline, task: &str) -> Result<()> {
    let mac = cfg!(target_os = "macos");
    let command = if mac { 227 } else { 224 };
    let shortcut = match task {
        "copy" => "C",
        "cut" => "X",
        "paste" => "V",
        "undo" => "Z",
        "redo" if mac => return out.chord(key("Z")?, &[command, 225]),
        "redo" => "Y",
        "zoomin" => "EQUAL",
        "zoomout" => "MINUS",
        "defaultzoom" => "0",
        "closewindow" if mac => "W",
        "minwindow" if mac => "M",
        "closewindow" => return out.chord(key("F4")?, &[226]),
        "maxwindow" if cfg!(windows) => return out.chord(key("UP_ARROW")?, &[227]),
        "minwindow" if cfg!(windows) => return out.chord(key("DOWN_ARROW")?, &[227]),
        "showdesktop" if cfg!(windows) => return out.chord(key("D")?, &[227]),
        _ => bail!("unsupported system shortcut “{task}”"),
    };
    out.chord(key(shortcut)?, &[command])
}

fn mouse_task(out: &mut Timeline, task: &str) -> Result<()> {
    match task {
        "leftclick" => out.click(0),
        "rightclick" => out.click(1),
        "middleclick" => out.click(2),
        "back" => out.click(3),
        "forward" => out.click(4),
        "doubleclick" => out.double_click(),
        "scrollup" => out.push(Step::Wheel(true)),
        "scrolldown" => out.push(Step::Wheel(false)),
        "scrollleft" => out.push(Step::HorizontalWheel(false)),
        "scrollright" => out.push(Step::HorizontalWheel(true)),
        "dpishift" | "dpidown" | "dpiup" | "gshift" => {
            bail!("assign DPI or layer changes on the device instead")
        }
        _ => bail!("unsupported mouse command"),
    }
}

fn text_block(out: &mut Timeline, row: Node<'_, '_>) -> Result<()> {
    ensure!(
        row.tag_name().name() == "text" && row.first_element_child().is_none(),
        "invalid text block"
    );
    let text: String = row
        .children()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect();
    ensure!(
        !text.is_empty() && text.len() <= crate::bindings::Sequence::MAX_TEXT_BYTES,
        "invalid text length"
    );
    match row.attribute("hasdelay") {
        None | Some("false" | "0") => out.push(Step::Text(text)),
        Some("true" | "1") => {
            let ms = attr(row, "delay")?
                .parse()
                .context("invalid typing delay")?;
            for (i, c) in text.chars().enumerate() {
                if i > 0 {
                    out.push(Step::Delay(ms))?;
                }
                out.push(Step::Text(c.to_string()))?;
            }
            Ok(())
        }
        _ => bail!("invalid typing delay flag"),
    }
}
