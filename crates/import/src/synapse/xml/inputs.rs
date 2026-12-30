//! Synapse 3 migration records carry set-1 scan codes in Makecode. The
//! version 4 editor stores virtual keys there and has a separate ScanCode.
use super::{Node, Step, child, text};
use crate::bindings::MacroPart;
use crate::synapse::{editor_rows, multimedia};
use anyhow::{Context, Result, bail, ensure};

pub(super) struct Format {
    pub legacy: bool,
    pub sequence: bool,
    pub uncertain_keys: bool,
    explicit_v4: bool,
}

pub(super) enum Row<'a, 'input> {
    Part(MacroPart),
    Event(Node<'a, 'input>),
}

const PHASES: &str = "Phased XML needs separate Press, Hold and Release sections. Import the local database or JSON.";

// Synapse 4 can omit the macro type from XML while retaining a lowercase
// phase directly on each editor row. Sort before decoding mouse masks and
// key edges. A row marked zero alone is also normal in a Standard macro.
pub(super) fn ordered<'a, 'input>(
    root: Node<'a, 'input>,
    list: Node<'a, 'input>,
    format: &Format,
) -> Result<Vec<Row<'a, 'input>>> {
    let mut phased = false;
    let mut other = false;
    for field in root.children().filter(|n| {
        matches!(
            n.tag_name().name(),
            "Type" | "macroType" | "MacroType" | "macroPlaybackOption"
        )
    }) {
        let value = field.text().unwrap_or_default().trim();
        if value.eq_ignore_ascii_case("phased") || value == "PhasedMacro" || value == "2" {
            phased = true;
        } else {
            other = true;
        }
    }
    let mut untagged = false;
    let mut groups: [Vec<_>; 3] = Default::default();
    for event in list.children().filter(|e| e.is_element()) {
        if event.has_tag_name("MacroEvent")
            && child(event, "Type").and_then(|n| n.text()).map(str::trim) == Some("actionBar")
        {
            continue;
        }
        let mut tags = event
            .children()
            .filter(|n| n.has_tag_name("phase") || n.has_tag_name("Phase"));
        let section = if let Some(tag) = tags.next() {
            ensure!(
                tags.next().is_none() && !tag.children().any(|n| n.is_element()),
                PHASES
            );
            match tag.text().map(str::trim) {
                Some("0") => 0,
                Some("1") => 1,
                Some("2") => 2,
                _ => bail!(PHASES),
            }
        } else {
            untagged = true;
            0
        };
        phased |= section != 0;
        groups[section].push(Row::Event(event));
    }
    if !phased {
        return Ok(std::mem::take(&mut groups[0]));
    }
    ensure!(
        !other && !untagged && !format.legacy && !format.sequence,
        PHASES
    );
    let mut ordered = Vec::new();
    for (part, rows) in [MacroPart::Press, MacroPart::Hold, MacroPart::Release]
        .into_iter()
        .zip(groups)
    {
        ordered.push(Row::Part(part));
        ordered.extend(rows);
    }
    Ok(ordered)
}

// The Windows set-1 codes for F13 through F23 are contiguous. F24 is
// separate. A bare Makecode 118 could also be a virtual F7, so only use
// this interpretation when the XML format or ScanCode confirms it.
fn scan(code: i64, extended: bool) -> Result<u8> {
    match (code, extended) {
        (0x64..=0x6e, false) => Ok(104 + (code - 0x64) as u8),
        (0x76, false) => Ok(115),
        _ => crate::bindings::keycodes::scan(code, extended),
    }
}

impl Format {
    pub fn read(
        root: Node<'_, '_>,
        list: Node<'_, '_>,
        version: Option<&str>,
        legacy_store: bool,
    ) -> Result<Self> {
        let declared = child(root, "Type").and_then(|n| n.text()).map(str::trim);
        let sequence = declared.is_some_and(|v| v.eq_ignore_ascii_case("sequence"));
        // These two fields are mandatory on Synapse 3's Macro contract,
        // including exports with just a single key and no delay markers.
        let mut migration = sequence
            || legacy_store
            || (child(root, "IsFolder").is_some() && child(root, "FolderGuid").is_some());
        let mut current = false;
        let mut tap = false;
        let mut extended_release = false;
        let mut movement = false;
        let mut ambiguous = false;
        // Unversioned exports from other editors may contain virtual keys.
        // Change the interpretation only with evidence of the old schema.
        for e in list.children().filter(|e| e.is_element()) {
            let kind = child(e, "Type").and_then(|n| n.text()).map(str::trim);
            current |= kind == Some("actionBar")
                || text(e, "ScanCode").is_some()
                || text(e, "flag").is_some();
            migration |= child(e, "MouseMovement").is_some()
                || (kind != Some("0") && child(e, "Delay").is_some());
            movement |= kind == Some("3");
            if matches!(kind, Some("1" | "2")) {
                // A one-key recording may have no delay or extension tag.
                // Use the scan table when a virtual key would be invalid.
                if version.is_none()
                    && !current
                    && !migration
                    && let Some(code) = text(e, "Makecode").and_then(|s| s.parse::<u16>().ok())
                    && let Ok(usage) = scan(i64::from(code), false)
                {
                    let vk = editor_rows::virtual_usage(code, false, false).ok();
                    migration |= multimedia::vk(code).is_none() && vk.is_none();
                    ambiguous |= vk != Some(usage);
                }
                migration |= text(e, "IsExtended").is_some()
                    || matches!(text(e, "MouseButton"), Some("45" | "46"));
                tap |= text(e, "State") == Some("2");
                extended_release |= text(e, "State") == Some("3");
            }
        }
        let legacy =
            matches!(version, Some("2" | "3")) || version.is_none() && !current && migration;
        // Missing key-up rows on old Sequence records mean one tap per
        // command. Version 4 uses bit 1 for extended keys instead.
        Ok(Self {
            legacy,
            uncertain_keys: version.is_none() && !current && !legacy && ambiguous,
            sequence: sequence || legacy && tap && !extended_release && !movement,
            explicit_v4: version == Some("4"),
        })
    }

    pub fn edges(&self, kind: &str, state: Option<&str>) -> Result<&'static [bool]> {
        Ok(match state {
            Some("2") if self.sequence && self.legacy => &[true, false],
            None if self.sequence => &[true, false],
            None if kind == "1" || !self.explicit_v4 => &[true],
            Some("0" | "2" | "down" | "Down") => &[true],
            Some("1" | "3" | "up" | "Up") => &[false],
            _ => bail!("Missing or unknown key state"),
        })
    }

    pub fn key(&self, e: Node<'_, '_>) -> Result<Input> {
        let explicit = text(e, "ScanCode").filter(|s| !s.is_empty() && *s != "0");
        let make = text(e, "Makecode");
        let extended = if self.legacy {
            match text(e, "IsExtended") {
                Some("true" | "True" | "1") => true,
                None | Some("false" | "False" | "0") => false,
                _ => bail!("Invalid extended key marker"),
            }
        } else {
            text(e, "flag")
                .and_then(|s| s.parse::<u32>().ok())
                .or_else(|| text(e, "State").and_then(|s| s.parse::<u32>().ok()))
                .unwrap_or_default()
                & 2
                != 0
        };
        if let Some(scan_code) = explicit.or(make.filter(|_| self.legacy)) {
            let code = i64::from(scan_code.parse::<u16>()?);
            if let Some(v) = multimedia::scan(code, extended) {
                return Ok(Input::Media(v));
            }
            return Ok(Input::Key(scan(code, extended)?));
        }
        let vk = make.context("Missing Makecode")?.parse()?;
        if let Some(v) = multimedia::vk(vk) {
            return Ok(Input::Media(v));
        }
        let numpad = child(e, "KeyEvent").and_then(|k| text(k, "Type")) == Some("Numpad");
        Ok(Input::Key(editor_rows::virtual_usage(
            vk, extended, numpad,
        )?))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Input {
    Key(u8),
    Media(u16),
}
impl Input {
    pub fn step(self, pressed: bool, media: &mut multimedia::Press) -> Result<Step> {
        Ok(match self {
            Self::Key(k) => {
                if pressed {
                    Step::Down(k)
                } else {
                    Step::Up(k)
                }
            }
            Self::Media(code) => media.event(code, pressed)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::decode;
    use super::*;

    #[test]
    fn phased_xml_reassembles_interleaved_gestures_before_decoding_edges() -> Result<()> {
        use MacroPart::{Hold, Press, Release};
        use Step::{Buttons, Delay, Down, Macro, Part, Up};
        let release = "<MacroEvent><Type>1</Type><KeyEvent><Makecode>65</Makecode><State>1</State></KeyEvent><phase>2</phase></MacroEvent>";
        let press = "<MacroEvent><Type>1</Type><KeyEvent><Makecode>65</Makecode><State>0</State></KeyEvent><phase>0</phase></MacroEvent>";
        let down = "<MacroEvent><Type>2</Type><MouseEvent><MouseButton>0</MouseButton><State>0</State></MouseEvent><phase>0</phase></MacroEvent>";
        let up = "<MacroEvent><Type>2</Type><MouseEvent><MouseButton>0</MouseButton><State>1</State></MouseEvent><phase>2</phase></MacroEvent>";
        let delay = "<MacroEvent><Type>0</Type><Number>0.125</Number><phase>1</phase></MacroEvent>";
        let call = "<MacroEvent><Type>7</Type><guid>child</guid><phase>1</phase></MacroEvent>";
        let doc = |rows: &str| {
            format!(
                "<Macro><Name>Gesture</Name><MacroEvents><MacroEvent><Type>actionBar</Type></MacroEvent>{rows}</MacroEvents><Version>4</Version></Macro>"
            )
        };
        for declared in ["", "<Type>Phased</Type>", "<macroType>2</macroType>"] {
            let xml =
                doc(&format!("{release}{press}")).replace("<Macro>", &format!("<Macro>{declared}"));
            assert_eq!(
                decode(xml.as_bytes())?[0].steps,
                [Part(Press), Down(4), Part(Hold), Part(Release), Up(4)]
            );
        }
        let xml = doc(&format!("{release}{delay}{up}{call}{press}{down}"));
        assert!(decode(xml.as_bytes()).is_err());
        let child = delay.replace("<phase>1</phase>", "");
        let bundle = format!(
            "<Macros>{xml}<Macro><Name>Wait</Name><Guid>child</Guid><MacroEvents>{child}</MacroEvents></Macro></Macros>"
        );
        assert_eq!(
            decode(bundle.as_bytes())?[0].steps,
            [
                Part(Press),
                Down(4),
                Buttons(1),
                Part(Hold),
                Delay(125),
                Macro("Wait".into()),
                Part(Release),
                Up(4),
                Buttons(0)
            ]
        );
        assert_eq!(
            decode(doc(&delay.replace(">1</phase>", ">2</phase>")).as_bytes())?[0].steps,
            [Part(Press), Part(Hold), Part(Release), Delay(125)]
        );
        let tap = doc(&format!("{press}{release}")).replace("<phase>2", "<phase>0");
        assert_eq!(decode(tap.as_bytes())?[0].steps, [Down(4), Up(4)]);
        assert_eq!(
            decode(tap.replace("<phase>0</phase>", "").as_bytes())?[0].steps,
            [Down(4), Up(4)]
        );
        for invalid in [
            doc(release),
            doc(&format!("{press}{release}")).replace("<phase>0</phase>", ""),
            doc(&format!("{press}{release}")).replace("<phase>2", "<phase>3"),
            doc(&format!("{press}{release}")).replace("<phase>2", "<phase>0</phase><phase>2"),
            doc(&format!("{press}{release}")).replace("<Macro>", "<Macro><Type>Sequence</Type>"),
            doc(&format!("{press}{release}")).replace("<Macro>", "<Macro><macroType>0</macroType>"),
            doc(&format!("{press}{release}")).replace("<Version>4", "<Version>3"),
            doc(&format!("{press}{release}"))
                .replace("<phase>0", "<phase>1")
                .replace("<phase>2", "<phase>0"),
        ] {
            assert!(decode(invalid.as_bytes()).is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn old_function_keys_use_set_one_only_with_scan_evidence() -> Result<()> {
        // The 2020 export identifies F24 as Makecode 118, with IsExtended
        // on another event. Use a separate synthetic sequence here.
        // https://insider.razer.com/systems-14/fn-key-other-key-customization-14869
        for (usage, code) in (104..=115).zip((0x64..=0x6e).chain([0x76])) {
            #[cfg(windows)]
            assert_eq!(unsynapsed_base::keycodes::code(usage), Some(code));
            let doc = format!(
                r#"<Macro><Name>Example</Name><MacroEvents>
              <MacroEvent><Type>1</Type><KeyEvent><Makecode>{code}</Makecode></KeyEvent></MacroEvent>
              <MacroEvent><Type>1</Type><KeyEvent><Makecode>{code}</Makecode><State>1</State></KeyEvent></MacroEvent>
              <MacroEvent><Type>1</Type><KeyEvent><Makecode>29</Makecode><IsExtended>true</IsExtended></KeyEvent></MacroEvent>
              <MacroEvent><Type>1</Type><KeyEvent><Makecode>29</Makecode><State>1</State><IsExtended>true</IsExtended></KeyEvent></MacroEvent>
            </MacroEvents></Macro>"#
            );
            assert_eq!(
                decode(doc.as_bytes())?[0].steps,
                [
                    Step::Down(usage),
                    Step::Up(usage),
                    Step::Down(228),
                    Step::Up(228)
                ]
            );
        }
        let unmarked = br#"<Macro><Name>Ambiguous</Name><MacroEvents>
          <MacroEvent><Type>1</Type><KeyEvent><Makecode>118</Makecode></KeyEvent></MacroEvent>
          <MacroEvent><Type>1</Type><KeyEvent><Makecode>118</Makecode><State>1</State></KeyEvent></MacroEvent>
        </MacroEvents></Macro>"#;
        let record = super::super::parse(unmarked)?.remove(0);
        assert!(record.uncertain_keys);
        assert_eq!(record.steps, [Step::Down(64), Step::Up(64)]);
        assert!(scan(0x6f, false).is_err());
        assert!(scan(0x76, true).is_err());
        Ok(())
    }

    #[test]
    fn versionless_xml_uses_the_complete_record_and_warns_on_an_ambiguous_single_key() -> Result<()>
    {
        // Structure checked against the public 2024 exports at
        // https://gist.github.com/myl7/085db70b12a75e8973ce3ae082c1365a .
        // Synthetic names, identifiers, actions and timings throughout.
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.XML");
        let doc = r#"<?xml version="1.0" encoding="utf-8"?>
          <Macro xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema">
            <Name>Example</Name><Guid>example</Guid>
            <MacroEvents>
              <MacroEvent><Type>1</Type><KeyEvent><Makecode>65</Makecode></KeyEvent></MacroEvent>
              <MacroEvent><Type>2</Type><MouseEvent><MouseButton>3</MouseButton><State>0</State></MouseEvent></MacroEvent>
              <MacroEvent><Type>2</Type><Delay>27</Delay><MouseEvent><MouseButton>3</MouseButton><State>1</State></MouseEvent></MacroEvent>
              <MacroEvent><Type>1</Type><Delay>35</Delay><KeyEvent><Makecode>65</Makecode><State>1</State></KeyEvent></MacroEvent>
            </MacroEvents>
            <IsFolder>false</IsFolder><FolderGuid>folder</FolderGuid>
          </Macro>"#;
        std::fs::write(&path, doc)?;
        for input in [&path, &dir.path().to_owned()] {
            let group = crate::synapse::read_group(std::slice::from_ref(input))?;
            assert!(group.warnings.is_empty());
            assert_eq!(
                group.drafts[0].steps,
                [
                    Step::Down(64),
                    Step::Buttons(4),
                    Step::Delay(27),
                    Step::Buttons(0),
                    Step::Delay(35),
                    Step::Up(64),
                ]
            );
        }
        let short = r#"<Macro><Name>Key</Name><MacroEvents>
          <MacroEvent><Type>1</Type><KeyEvent><Makecode>65</Makecode></KeyEvent></MacroEvent>
          <MacroEvent><Type>1</Type><KeyEvent><Makecode>65</Makecode><State>1</State></KeyEvent></MacroEvent>
        </MacroEvents></Macro>"#;
        std::fs::write(&path, short)?;
        let group = crate::synapse::read_group(std::slice::from_ref(&path))?;
        assert_eq!(group.drafts[0].steps, [Step::Down(4), Step::Up(4)]);
        assert_eq!(group.warnings.len(), 1);
        assert!(group.warnings[0].contains("virtual keys"));
        let current = short.replace(
            "<KeyEvent>",
            "<KeyEvent><ScanCode>29</ScanCode><flag>2</flag>",
        );
        std::fs::write(&path, current)?;
        let group = crate::synapse::read_group(&[path])?;
        assert!(group.warnings.is_empty());
        assert_eq!(group.drafts[0].steps, [Step::Down(228), Step::Up(228)]);
        Ok(())
    }

    #[test]
    fn old_makecode_and_horizontal_wheel_use_migration_ids() -> Result<()> {
        let data = r#"<Macro><Name>Legacy</Name><MacroEvents>
            <MacroEvent><Type>1</Type><KeyEvent><Makecode>30</Makecode></KeyEvent></MacroEvent>
            <MacroEvent><Type>1</Type><Delay>45</Delay><KeyEvent><Makecode>30</Makecode><State>1</State></KeyEvent></MacroEvent>
            <MacroEvent><Type>1</Type><KeyEvent><Makecode>29</Makecode><IsExtended>true</IsExtended></KeyEvent></MacroEvent>
            <MacroEvent><Type>1</Type><KeyEvent><Makecode>29</Makecode><IsExtended>true</IsExtended><State>1</State></KeyEvent></MacroEvent>
            <MacroEvent><Type>2</Type><MouseEvent><MouseButton>45</MouseButton></MouseEvent></MacroEvent>
            <MacroEvent><Type>2</Type><MouseEvent><MouseButton>46</MouseButton></MouseEvent></MacroEvent>
            <MacroEvent><Type>2</Type><MouseEvent><MouseButton>9</MouseButton></MouseEvent></MacroEvent>
            <MacroEvent><Type>2</Type><MouseEvent><MouseButton>10</MouseButton></MouseEvent></MacroEvent>
        </MacroEvents></Macro>"#;
        for version in ["", "<Version>3</Version>"] {
            let doc = data.replace("<Name>", &format!("{version}<Name>"));
            assert_eq!(
                decode(doc.as_bytes())?[0].steps,
                [
                    Step::Down(4),
                    Step::Delay(45),
                    Step::Up(4),
                    Step::Down(228),
                    Step::Up(228),
                    Step::HorizontalWheel(false),
                    Step::HorizontalWheel(true),
                    Step::Wheel(true),
                    Step::Wheel(false)
                ]
            );
        }
        assert!(decode(data.replace("true", "bogus").as_bytes()).is_err());
        assert!(
            decode(
                data.replace("<Name>", "<Version>4</Version><Name>")
                    .as_bytes()
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn unversioned_short_key_and_explicit_version_four_keep_distinct_meanings() -> Result<()> {
        let xml = r#"<Macro><Name>Short</Name><MacroEvents><MacroEvent><Type>1</Type><KeyEvent><Makecode>30</Makecode></KeyEvent></MacroEvent><MacroEvent><Type>1</Type><KeyEvent><Makecode>30</Makecode><State>1</State></KeyEvent></MacroEvent></MacroEvents></Macro>"#;
        assert_eq!(
            decode(xml.as_bytes())?[0].steps,
            [Step::Down(4), Step::Up(4)]
        );
        assert!(
            decode(
                xml.replace("<Name>", "<Version>4</Version><Name>")
                    .as_bytes()
            )
            .is_err()
        );
        let vk = xml.replace(">30<", ">65<");
        assert_eq!(
            decode(vk.as_bytes())?[0].steps,
            [Step::Down(4), Step::Up(4)]
        );
        let old = vk.replace("<Name>", "<Version>3</Version><Name>");
        assert_eq!(
            decode(old.as_bytes())?[0].steps,
            [Step::Down(64), Step::Up(64)]
        );
        Ok(())
    }

    #[test]
    fn sequence_taps_are_whole_commands_without_confusing_extended_keys() -> Result<()> {
        let source = r#"<Macro><Name>Steps</Name><Version>3</Version><MacroEvents>
            <MacroEvent><Type>1</Type><KeyEvent><Makecode>30</Makecode><State>2</State></KeyEvent></MacroEvent>
            <MacroEvent><Type>2</Type><MouseEvent><MouseButton>1</MouseButton><State>2</State></MouseEvent></MacroEvent>
            <MacroEvent><Type>2</Type><MouseEvent><MouseButton>46</MouseButton></MouseEvent></MacroEvent>
        </MacroEvents></Macro>"#;
        let marker = Step::Part(MacroPart::Sequence);
        let expected = vec![
            marker.clone(),
            Step::Down(4),
            Step::Up(4),
            marker.clone(),
            Step::Buttons(1),
            Step::Buttons(0),
            marker,
            Step::HorizontalWheel(true),
        ];
        assert_eq!(decode(source.as_bytes())?[0].steps, expected);
        let explicit = source
            .replace("<Version>3</Version>", "<Type>Sequence</Type>")
            .replace("<State>2</State>", "");
        assert_eq!(decode(explicit.as_bytes())?[0].steps, expected);
        let current = r#"<Macro><Version>4</Version><Name>Current</Name><MacroEvents>
            <MacroEvent><Type>1</Type><KeyEvent><Makecode>13</Makecode><State>2</State></KeyEvent></MacroEvent>
            <MacroEvent><Type>1</Type><KeyEvent><Makecode>13</Makecode><State>3</State></KeyEvent></MacroEvent>
        </MacroEvents></Macro>"#;
        assert_eq!(
            decode(current.as_bytes())?[0].steps,
            [Step::Down(88), Step::Up(88)]
        );
        assert!(
            decode(
                current
                    .replace("<Name>", "<Type>Phased</Type><Name>")
                    .as_bytes()
            )
            .is_err()
        );
        Ok(())
    }
}
