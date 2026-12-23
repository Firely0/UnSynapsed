//! Reduced XML layouts from public ckb-next/CerealPirate test4 and test5,
//! thadguidry/iCUE_profiles and the CUE 1 forum example (topic 114196).
use super::*;

fn record(id: u32, class: &str, data: &str) -> String {
    let tag = if class.is_empty() {
        String::new()
    } else {
        format!("<polymorphic_name>{class}</polymorphic_name>")
    };
    let class_id = if class.is_empty() {
        id
    } else {
        id | 0x8000_0000
    };
    format!(
        "<value0><polymorphic_id>{class_id}</polymorphic_id>{tag}\
             <ptr_wrapper><data>{data}</data></ptr_wrapper></value0>"
    )
}

fn action(name: &str, repeat: &str, rows: &str) -> String {
    record(
        7,
        "MacroAction",
        &format!(
            "<base><name>{name}</name>{repeat}</base>\
        <events size=\"dynamic\">{rows}</events>"
        ),
    )
}

fn archive(rows: &str) -> String {
    format!("<cereal><value0>{rows}</value0></cereal>")
}

fn key(name: &str, sub: &str) -> String {
    format!("<keys size=\"dynamic\"><value0>{name}</value0></keys><sub>{sub}</sub>")
}

#[test]
fn installed_cue_and_exported_profiles_share_class_and_object_references() -> Result<()> {
    let down = record(53, "KeyboardMacroActionEvent", &key("LeftCtrl", "KeyPress"));
    let up = record(53, "", &key("LeftCtrl", "KeyRelease"));
    let delay = record(
        78,
        "DelayMacroActionEvent",
        "<useRandom>false</useRandom><delay>1</delay>",
    )
    .replace("<ptr_wrapper>", "<ptr_wrapper><id>2147483651</id>");
    let shared_delay =
        "<value3><polymorphic_id>78</polymorphic_id><ptr_wrapper><id>3</id></ptr_wrapper></value3>";
    let body = action(
        "Ctrl &amp; wait",
        "",
        &format!("{down}{delay}{shared_delay}{up}"),
    )
    .replace(
        "<ptr_wrapper><data><base>",
        "<ptr_wrapper><id>2147483650</id><data><base>",
    );
    let copy =
        "<first><polymorphic_id>7</polymorphic_id><ptr_wrapper><id>2</id></ptr_wrapper></first>";
    let extra = record(
        8,
        "LaunchAction",
        "<base><name>Ignore</name></base><programPath>ignored.exe</programPath>",
    );
    for (file, document) in [
        (
            "saved.cueprofile",
            archive(&format!("<profile>{body}{copy}{extra}</profile>")),
        ),
        (
            "profile.cueprofiledata",
            format!("<cereal><profile><name>Default</name>{body}{copy}{extra}</profile></cereal>"),
        ),
        (
            "actions.cuelibrary",
            archive(&format!("{body}{copy}{extra}")),
        ),
    ] {
        let mut warnings = vec![];
        let list = parse(file, document.as_bytes(), &mut warnings)?.unwrap();
        assert!(warnings.is_empty());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Ctrl & wait");
        assert_eq!(
            list[0].steps,
            [
                Step::Down(224),
                Step::Delay(1),
                Step::Delay(1),
                Step::Up(224)
            ]
        );
    }
    Ok(())
}

#[test]
fn fixed_repeats_keep_the_gap_between_passes_and_never_after_the_last() -> Result<()> {
    let key = record(
        2,
        "KeyboardMacroActionEvent",
        "<keys><value0>LeftShift</value0><value1>PageDown</value1></keys><sub>KeyStroke</sub>",
    );
    let finite = "<repeatOptions><repeatMode>Repeat</repeatMode><repeatCount>4</repeatCount>\
              <delayMode>Random</delayMode><randomDelayFrom>50</randomDelayFrom>\
              <randomDelayTo>500</randomDelayTo></repeatOptions>";
    let toggle = "<repeatOptions><repeatMode>RepeatConstantly</repeatMode>\
             <delayMode>Constant</delayMode><delay>10</delay></repeatOptions>\
             <executionHints><execHint>Toggle</execHint></executionHints>";
    let xml = archive(&format!(
        "{}{}",
        action("Chord", finite, &key),
        action("Toggle", toggle, &key)
    ));
    let mut warnings = vec![];
    let list = parse("sample.xml", xml.as_bytes(), &mut warnings)?.unwrap();
    assert_eq!(list.len(), 2);
    let chord = [Step::Down(225), Step::Down(78), Step::Up(78), Step::Up(225)];
    let expected = [
        chord.as_slice(),
        &[Step::LoopStart(3), Step::RandomDelay(50, 500)],
        &chord,
        &[Step::LoopEnd],
    ]
    .concat();
    assert_eq!(list[0].steps, expected);
    assert_eq!(
        list[1].steps,
        [chord.as_slice(), &[Step::Delay(10)]].concat()
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("Toggle"));
    Ok(())
}

#[test]
fn linked_cue_release_actions_keep_their_phase_and_independent_loops() -> Result<()> {
    use crate::bindings::MacroPart::{Hold, Press, Release};
    let stroke = record(
        2,
        "KeyboardMacroActionEvent",
        &key("NonUsTilde", "KeyStroke"),
    );
    let repeat = "<repeatOptions><repeatMode>Repeat</repeatMode><repeatCount>2</repeatCount>\
        <delayMode>Constant</delayMode><delay>0</delay></repeatOptions>";
    let target = action("Release", repeat, &stroke).replacen(
        "<ptr_wrapper>",
        "<ptr_wrapper><id>2147483651</id>",
        1,
    );
    let link = |ptr: &str| {
        format!(
            "<attachedActions><value0><key>ReleaseAction</key>\
        <value><locked_ptr>{ptr}</locked_ptr></value></value0></attachedActions>"
        )
    };
    let full = link(
        target
            .strip_prefix("<value0>")
            .unwrap()
            .strip_suffix("</value0>")
            .unwrap(),
    );
    let alias = link("<polymorphic_id>7</polymorphic_id><ptr_wrapper><id>3</id></ptr_wrapper>");
    let doc = archive(&format!(
        "{}{}",
        action("Only on release", &full, ""),
        action("Both", &alias, &stroke)
    ));
    let mut warnings = vec![];
    let list = parse("saved.cueprofile", doc.as_bytes(), &mut warnings)?.unwrap();
    assert!(warnings.is_empty());
    assert_eq!(list.len(), 3);
    let tail = [
        Step::LoopStart(2),
        Step::Down(50),
        Step::Up(50),
        Step::LoopEnd,
    ];
    let markers = [Step::Part(Hold), Step::Part(Release)];
    let press = [Step::Part(Press), Step::Down(50), Step::Up(50)];
    assert_eq!(list[0].steps, [&press[..1], &markers, &tail].concat());
    assert_eq!(list[1].steps, tail);
    assert_eq!(list[2].steps, [press.as_slice(), &markers, &tail].concat());
    Ok(())
}

#[test]
fn cyclic_attachments_and_external_programs_are_never_followed() -> Result<()> {
    let tap = record(2, "ConsumerDeviceMacroActionEvent", "<cdu>226</cdu>");
    let app = "<polymorphic_id>2147483656</polymorphic_id><polymorphic_name>LaunchApplicationAction</polymorphic_name>\
        <ptr_wrapper><data><programPath>ignored.exe</programPath></data></ptr_wrapper>";
    let cycle = "<polymorphic_id>7</polymorphic_id><ptr_wrapper><id>1</id></ptr_wrapper>";
    for pointer in [cycle, app] {
        let linked = format!(
            "<attachedActions><value0><key>ReleaseAction</key><value>\
            <locked_ptr>{pointer}</locked_ptr></value></value0></attachedActions>"
        );
        let main = action("One", &linked, &tap).replacen(
            "<ptr_wrapper>",
            "<ptr_wrapper><id>2147483649</id>",
            1,
        );
        let mut warnings = vec![];
        let list = parse("saved.cueprofile", archive(&main).as_bytes(), &mut warnings)?.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].steps, [Step::Media(226), Step::Media(0)]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Attached actions"));
    }
    Ok(())
}

#[test]
fn explicit_cue_release_and_both_use_phased_playback() -> Result<()> {
    use crate::bindings::MacroPart::{Hold, Press, Release};
    for (trigger, old) in [("OnRelease", "release"), ("OnBoth", "both")] {
        let tap = record(2, "KeyboardMacroActionEvent", &key("A", "KeyStroke"));
        let hints = format!("<executionHints><execHint>{trigger}</execHint></executionHints>");
        let doc = archive(&action("Volume", &hints, &tap));
        let legacy = format!(
            r#"<actions><Action Type="macro" version="5"><Name>Tap</Name>
            <ExecutionHints><ExecEvent>{old}</ExecEvent></ExecutionHints>
            <RepeatOptions><Mode>0</Mode></RepeatOptions><Macro>
            <KeyboardEvent SubType="Press"><Key>A</Key></KeyboardEvent>
            <KeyboardEvent SubType="Release"><Key>A</Key></KeyboardEvent>
            </Macro></Action></actions>"#
        );
        let mut expected = vec![Step::Part(Press)];
        if trigger == "OnBoth" {
            expected.extend([Step::Down(4), Step::Up(4)]);
        }
        expected.extend([
            Step::Part(Hold),
            Step::Part(Release),
            Step::Down(4),
            Step::Up(4),
        ]);
        for (file, data) in [("recording.cueprofile", doc), ("tap.act", legacy)] {
            let mut warnings = vec![];
            let list = parse(file, data.as_bytes(), &mut warnings)?.unwrap();
            assert!(warnings.is_empty());
            assert_eq!(list[0].steps, expected);
        }
    }
    Ok(())
}

#[test]
fn consumer_actions_are_taps_while_media_key_edges_keep_their_delay() -> Result<()> {
    let tap = record(2, "ConsumerDeviceMacroActionEvent", "<cdu>205</cdu>");
    let down = record(3, "KeyboardMacroActionEvent", &key("VolumeUp", "KeyPress"));
    let wait = record(4, "DelayMacroActionEvent", "<delay>50</delay>");
    let up = record(3, "", &key("VolumeUp", "KeyRelease"));
    let rows = action("Volume", "", &format!("{tap}{down}{wait}{up}"));
    let overlap = action("Overlap", "", &format!("{down}{tap}{up}"));
    let invalid = action("Invalid", "", &record(2, "", "<cdu>65535</cdu>"));
    let document = archive(&format!("{rows}{overlap}{invalid}"));
    let mut warnings = vec![];
    let list = parse("saved.cueprofile", document.as_bytes(), &mut warnings)?.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        list[0].steps,
        [
            Step::Media(0xcd),
            Step::Media(0),
            Step::Media(0xe9),
            Step::Delay(50),
            Step::Media(0),
        ]
    );
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].contains("Overlap"));
    assert!(warnings[1].contains("consumer usage"));
    Ok(())
}

#[test]
fn rejects_bad_macros_individually_including_unpaired_and_oversized_rows() -> Result<()> {
    let good = record(
        2,
        "MouseButtonMacroActionEvent",
        "<button>4</button><sub>ButtonClick</sub>",
    );
    let bad_rows = [
        record(3, "GamepadButtonMacroActionEvent", ""),
        record(4, "KeyboardMacroActionEvent", &key("A", "KeyPress")),
        record(4, "", &key("Unknown", "KeyStroke")),
        record(5, "MouseScrollMacroActionEvent", "<x>-2147483648</x><y>0</y>"),
        record(6, "DelayMacroActionEvent", "<useRandom>true</useRandom><delayMin>3</delayMin><delayMax>2</delayMax>"),
        record(2, "", "<button>3</button><sub>ButtonClick</sub>"),
        "<value1><polymorphic_id>2</polymorphic_id><ptr_wrapper><id>555</id></ptr_wrapper></value1>".into(),
    ];
    let mut body = String::new();
    for bad in &bad_rows {
        body.push_str(&action("Partial", "", &format!("{good}{bad}")));
    }
    body.push_str(&action("Middle", "", &good));
    let mut warnings = vec![];
    let list = parse("mixed.cueprofile", archive(&body).as_bytes(), &mut warnings)?.unwrap();
    assert_eq!(warnings.len(), bad_rows.len());
    assert!(warnings[0].contains("Gamepad"));
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Middle");
    assert_eq!(list[0].steps, [Step::Buttons(4), Step::Buttons(0)]);
    Ok(())
}

#[test]
fn desktop_positions_accumulate_offsets_in_screen_pixels() -> Result<()> {
    let canvas = OnceCell::from(Canvas {
        screen: Some([800, 600]),
        scale: 2.,
    });
    let mut timeline = Timeline::new(&canvas);
    for (x, y, absolute) in [
        (4, 6, false),
        (-2, 2, false),
        (400, 300, true),
        (400, 300, false),
    ] {
        let xml = format!("<data><x>{x}</x><y>{y}</y><isAbsolute>{absolute}</isAbsolute></data>");
        let doc = Document::parse(&xml)?;
        timeline.event("MouseMoveMacroActionEvent", doc.root_element())?;
    }
    assert_eq!(
        timeline.steps,
        [
            Step::Offset(2, 3),
            Step::Offset(1, 4),
            Step::Cursor(32768, 32768),
            Step::Cursor(65535, 65535)
        ]
    );
    Ok(())
}

#[test]
fn legacy_action_and_profile_preserve_keys_clicks_scroll_and_repeats() -> Result<()> {
    let action = r#"<actions><Action Type="macro" version="5"><Name>Cycle</Name>
        <RepeatOptions version="1"><Mode>1</Mode><AmountOfRepeats>3</AmountOfRepeats>
        <DelayMode>0</DelayMode><Delay>0</Delay></RepeatOptions><Macro>
        <KeyboardEvent SubType="Press"><Key>Enter</Key></KeyboardEvent>
        <DelayEvent DelayLength="1"/>
        <MouseButtonEvent SubType="ButtonClick"><Button>Right</Button></MouseButtonEvent>
        <DelayEvent DelayLengthMin="5" DelayLengthMax="15"/>
        <MouseScrollEvent><Horizontal>1</Horizontal><Vertical>-2</Vertical></MouseScrollEvent>
        <KeyboardEvent SubType="Release"><Key>Enter</Key></KeyboardEvent>
        </Macro></Action></actions>"#;
    for (file, data) in [
        ("single.act", action.to_string()),
        (
            "all.prf",
            format!("<ExportedEverything>{action}</ExportedEverything>"),
        ),
    ] {
        let mut warnings = vec![];
        let list = parse(file, data.as_bytes(), &mut warnings)?.unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            list[0].steps,
            [
                Step::LoopStart(3),
                Step::Down(40),
                Step::Delay(1),
                Step::Buttons(2),
                Step::Buttons(0),
                Step::RandomDelay(5, 15),
                Step::HorizontalWheel(true),
                Step::Wheel(false),
                Step::Wheel(false),
                Step::Up(40),
                Step::LoopEnd
            ]
        );
    }
    Ok(())
}

#[test]
fn a_cue_library_can_mix_profiles_and_regular_actions_with_one_macro() -> Result<()> {
    use crate::synapse::read_group;
    use std::fs;
    let dir = tempfile::tempdir()?;
    let root = dir.path().to_owned();
    let command = r#"<Action Type="modeSwitch" version="5"><Name>Typing mode</Name></Action>"#;
    fs::write(
        root.join("mode.act"),
        format!("<actions>{command}</actions>"),
    )?;
    // CUE 1 v4 profile structure from the public qguv/csgo.prf example.
    let profile =
        "<profiles><profile version=\"1\"><name>Default</name><devices/></profile></profiles>";
    fs::write(
        root.join("lighting.prf"),
        format!("<ExportedEverything>{profile}</ExportedEverything>"),
    )?;
    fs::write(
        root.join("shortcuts.PRF"),
        format!("<ExportedEverything>{profile}<Actions>{command}</Actions></ExportedEverything>"),
    )?;
    let file = root.join("shortcut.ACT");
    fs::write(
        &file,
        r#"<actions><Action Type="macro" version="5"><Name>One</Name><Macro>
        <KeyboardEvent SubType="Stroke"><Key>A</Key></KeyboardEvent>
        </Macro></Action></actions>"#,
    )?;
    let legacy = read_group(std::slice::from_ref(&root))?;
    assert_eq!(legacy.drafts.len(), 1);
    assert_eq!(legacy.drafts[0].name, "One");
    assert_eq!(legacy.drafts[0].steps, [Step::Down(4), Step::Up(4)]);
    assert!(legacy.warnings.is_empty());
    // Current iCUE exports and installed data can also consist entirely
    // of lighting, remaps and library metadata.
    fs::write(
        root.join("empty.cueprofile"),
        archive("<profile><name>Lighting</name></profile>"),
    )?;
    fs::write(
        root.join("installed.cueprofiledata"),
        "<cereal><profile><name>Default</name></profile></cereal>",
    )?;
    fs::write(
        root.join("actions.cuelibrary"),
        archive(&record(8, "KeyRemapAction", "<base/>")),
    )?;
    let all = read_group(&[root])?;
    assert_eq!(all.drafts, legacy.drafts);
    assert!(all.warnings.is_empty());
    Ok(())
}

#[test]
fn explicit_empty_broken_and_unrelated_cue_selections_still_fail() -> Result<()> {
    use crate::synapse::read_group;
    let dir = tempfile::tempdir()?;
    for (file, content) in [
        (
            "plain.act",
            r#"<actions><Action Type="dpi"><Name>DPI</Name></Action></actions>"#,
        ),
        (
            "partial.act",
            r#"<actions><Action Type="macro"><Name>Broken</Name></Action></actions>"#,
        ),
        ("missing.prf", "<Actions><Action/></Actions>"),
        ("unrelated.prf", "<profile><name>Not CUE</name></profile>"),
        ("broken.cueprofile", "<cereal><profile>"),
        ("broken.cuelibrary", "<cereal><value0></cereal>"),
        (
            "no-macros.cueprofiledata",
            "<cereal><profile><name>Lighting</name></profile></cereal>",
        ),
    ] {
        let path = dir.path().join(file);
        std::fs::write(&path, content)?;
        assert!(read_group(&[path]).is_err(), "{file}");
    }
    Ok(())
}

#[test]
fn unrelated_xml_and_dtds_are_never_treated_as_profiles() -> Result<()> {
    let mut warnings = vec![];
    assert!(
        parse(
            "other.prf",
            b"<Macro><Name>MacroAction</Name></Macro>",
            &mut warnings
        )?
        .is_none()
    );
    assert!(
        parse(
            "other.xml",
            b"<cereal><name>MacroAction</name></cereal>",
            &mut warnings
        )?
        .is_none()
    );
    assert!(
        parse(
            "bad.cueprofile",
            b"<!DOCTYPE cereal [<!ENTITY surprise 'test'>]><cereal>&surprise;</cereal>",
            &mut warnings
        )
        .is_err()
    );
    assert!(warnings.is_empty());
    Ok(())
}
