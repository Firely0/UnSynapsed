//! Synapse 2 stores a separate EventList with packed HID pairs. Its
//! migration reader treats HID and Button as hex, State and Delay as decimal.
//! Mod is extra key metadata, not a list of modifiers to press.
use super::{Node, Record, Step, child, inputs::Input, legacy_button, mouse_row};
use crate::{
    bindings::{MEDIA, key_name},
    synapse::multimedia,
};
use anyhow::{Context, Result, bail, ensure};

pub(super) fn record(root: Node<'_, '_>) -> Result<Record> {
    ensure!(
        child(root, "MacroEvents").is_none() && child(root, "IsFolder").is_none(),
        "Ambiguous Synapse 2 and 3 macro data"
    );
    let name = child(root, "MacroName")
        .and_then(|e| e.text())
        .context("Missing Synapse 2 macro name")?;
    let list = child(root, "EventList").context("Missing Synapse 2 event list")?;
    let mut mask = 0;
    let mut media = multimedia::Press::default();
    let mut steps = vec![];
    for event in list.children().filter(|e| e.is_element()) {
        ensure!(event.has_tag_name("Event"), "Unknown event in {name}");
        let value = |key| {
            child(event, key)
                .and_then(|n| n.text())
                .map(str::trim)
                .with_context(|| format!("Missing {key} in {name}"))
        };
        let down = match child(event, "State") {
            None => true,
            Some(_) => match value("State")? {
                "0" => true,
                "1" => false,
                _ => bail!("Unknown Synapse 2 key state in {name}"),
            },
        };
        steps.push(
            match event
                .attribute("id")
                .context("Missing Synapse 2 event type")?
            {
                "DELAY" => Step::Delay(value("Delay")?.parse()?),
                "KEYBOARD" => {
                    let hid = u32::from_str_radix(value("HID")?, 16)?;
                    let usage = hid as u16;
                    let input = match hid >> 16 {
                        7 if usage <= 255 && key_name(usage as u8) != "?" => {
                            Input::Key(usage as u8)
                        }
                        12 if MEDIA.iter().any(|&(code, _)| usage == code) => Input::Media(usage),
                        _ => bail!("Unsupported Synapse 2 HID code {hid:08X} in {name}"),
                    };
                    input.step(down, &mut media)?
                }
                "MOUSE" => {
                    let id = legacy_button(u8::from_str_radix(value("Button")?, 16)?)?;
                    mouse_row(&mut mask, id, down)?
                }
                other => bail!("Unsupported Synapse 2 action {other} in {name}"),
            },
        );
    }
    media.idle()?;
    // Synapse 2 has no macro-call event. Its UUID must not accidentally
    // resolve an unrelated Synapse 3 or 4 caller in a mixed selection.
    Ok(Record {
        name: name.to_owned(),
        error: None,
        guid: None,
        is_folder: false,
        parent: None,
        store: None,
        delay_mode: 0,
        uncertain_keys: false,
        steps,
    })
}

#[cfg(test)]
mod tests {
    use super::{super::decode, *};

    const V2: &str = r#"<Macro><MacroName>Arrow &amp; wheel</MacroName>
        <UUID>CC3306CA-0000-4000-0000-000000000001</UUID>
        <EventList>
            <Event id="KEYBOARD"><HID>07004F</HID><Mod>27004D00CD</Mod><State>0</State></Event>
            <Event id="MOUSE"><Button>02</Button><State>0</State></Event>
            <Event id="DELAY"><Delay>350</Delay></Event>
            <Event id="KEYBOARD"><HID>07004F</HID><State>1</State></Event>
            <Event id="MOUSE"><Button>02</Button><State>1</State></Event>
            <Event id="MOUSE"><Button>0A</Button></Event>
            <Event id="MOUSE"><Button>2D</Button></Event>
            <Event id="KEYBOARD"><HID>000C00E9</HID></Event>
            <Event id="KEYBOARD"><HID>000C00E9</HID><State>1</State></Event>
            <Event id="DELAY"><Delay>1</Delay></Event>
        </EventList></Macro>"#;

    #[test]
    fn packed_hid_and_mouse_inputs_keep_timing() -> Result<()> {
        let m = decode(V2.as_bytes())?.remove(0);
        assert_eq!(m.name, "Arrow & wheel");
        assert_eq!(
            m.steps,
            [
                Step::Down(79),
                Step::Buttons(2),
                Step::Delay(350),
                Step::Up(79),
                Step::Buttons(0),
                Step::Wheel(false),
                Step::HorizontalWheel(false),
                Step::Media(0xe9),
                Step::Media(0),
                Step::Delay(1),
            ]
        );
        let utf16 = [0xff, 0xfe]
            .into_iter()
            .chain(V2.encode_utf16().flat_map(u16::to_le_bytes))
            .collect::<Vec<_>>();
        assert_eq!(decode(&utf16)?, [m]);
        Ok(())
    }

    #[test]
    fn bad_or_mixed_event_lists_are_never_silently_truncated() {
        for bad in [
            V2.replace("07004F", "01004F"),
            V2.replace("0A", "00"),
            V2.replace("350", "-1"),
            V2.replace("<State>1", "<State>2"),
            V2.replace("<EventList>", "<MacroEvents/><EventList>"),
            V2.replace("KEYBOARD", "SCRIPT"),
        ] {
            assert!(decode(bad.as_bytes()).is_err());
        }
    }
}
