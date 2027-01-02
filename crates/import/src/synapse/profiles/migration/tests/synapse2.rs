//! Generated Synapse 2 profiles. Never install their old program associations.
use super::*;
use crate::bindings::ActionKind;

const V2_MACRO: &str = r#"<Macro><MacroName>Tap</MacroName>
<UUID>F2B45A87-1647-4AE1-BA8C-6E536A8F9502</UUID><EventList>
<Event id="KEYBOARD"><HID>070005</HID><State>0</State></Event>
<Event id="DELAY"><Delay>13</Delay></Event>
<Event id="KEYBOARD"><HID>070005</HID><State>1</State></Event></EventList></Macro>"#;
const KEYS: &str = r#"<KeyList>
<Key id="070004"><Assignment id="SINGLEKEY"><HID>070045</HID><Modifiers>05</Modifiers><Mod>00005800D8</Mod></Assignment></Key>
<Key id="070005"><Assignment id="SINGLEKEY"><HID>070005</HID></Assignment></Key>
<Key id="070006"><Assignment id="APPLICATION"><Path>untrusted.exe</Path></Assignment></Key>
</KeyList><DKMPages><Page><DKMList>
<DKM id="DKMKBM1"><Assignment id="MACRO"><UUID>f2b45a87-1647-4ae1-ba8c-6e536a8f9502</UUID><Playback>MULTIPLE</Playback><Repeat>3</Repeat></Assignment></DKM>
<DKM id="DKMKBM2"><Assignment id="VOLUMEUP"/></DKM>
<DKM id="DKMKBM3"><Assignment id="DBLCLICK"/></DKM>
</DKMList></Page></DKMPages>"#;

fn profile(pid: u16, device: &str, body: &str) -> String {
    format!(
        "<Profile><ProfileName>Desk &amp; work</ProfileName>
        <UUID>46EF7F3E-3C8F-4BF1-8595-608F6FF8BE01</UUID>
        <Device><PID>{pid}</PID><VID>5426</VID><DeviceType>{device}</DeviceType></Device>
        <Application>untrusted.exe</Application>{body}</Profile>"
    )
}

fn backup(root: &Path, entries: &[(&str, &str)]) -> Result<std::path::PathBuf> {
    let file = zip(root, entries)?;
    let archive = file.with_extension("RazerSynapse");
    fs::rename(file, &archive)?;
    Ok(archive)
}

#[test]
fn account_import_resolves_only_legacy_ids_in_the_selected_snapshot() -> Result<()> {
    for pid in [0x011a, 0x011b] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        put(
            root,
            "Devices/BlackWidow 2014/Profiles/one.xml",
            profile(pid, "Keyboard", KEYS),
        )?;
        put(root, "Macros/a.xml", V2_MACRO)?;
        put(
            root,
            "Macros/b.xml",
            V2_MACRO.replace("Tap", "Unrelated").replace("F2B4", "8888"),
        )?;
        let mut source = Source::read(root, || false)?;
        assert_eq!(source.profiles.len(), 1);
        assert!(source.profiles[0].supported && !source.profiles[0].selected);
        assert_eq!(source.profiles[0].skipped, 1);
        assert!(source.macros.iter().all(|m| !m.selected));
        assert!(source.games.is_empty());
        source.profiles[0].selected = true;
        let mut local = Library::default();
        let existing = local.products.entry(pid).or_default();
        existing
            .entries
            .insert("Personal".into(), Default::default());
        existing.selected = "Personal".into();
        local.macros.push(Sequence {
            name: "Tap".into(),
            steps: vec![Step::Delay(50)],
        });
        let staged = stage(source, &local)?;
        assert!(staged.games.is_empty());
        let lib = &staged.merged.library;
        assert_eq!(lib.macros.len(), 2);
        let set = &lib.products[&pid];
        assert_eq!(set.selected, "Personal");
        assert_eq!(
            set.entries["Personal"],
            local.products[&pid].entries["Personal"]
        );
        let layers = &set.entries["Desk & work"];
        assert!(layers[1].is_empty() && set.onboard.is_empty());
        let keys = &layers[0];
        assert_eq!(keys.len(), 4, "{keys:?}");
        let a = &keys["KEY_A"].binding;
        assert_eq!((a.kind, a.value, a.mods), (ActionKind::Shortcut, 69, 5));
        assert_eq!(keys["DKM_M_02"].binding.kind, ActionKind::Media);
        assert_eq!(keys["DKM_M_03"].binding.kind, ActionKind::DoubleClick);
        let first = &keys["DKM_M_01"];
        assert_eq!(
            (first.binding.kind, first.binding.count),
            (ActionKind::MacroRepeat, 3)
        );
        let seq = lib
            .macros
            .iter()
            .find(|m| Some(&m.name) == first.name.as_ref())
            .unwrap();
        assert_ne!(seq.name, "Tap");
        assert_eq!(seq.steps, [Step::Down(5), Step::Delay(13), Step::Up(5)]);
    }
    Ok(())
}

#[test]
fn archive_uses_the_active_map_and_physical_tilt_not_vertical_scroll() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let body = r#"<Keymap><ActiveKeymap>2</ActiveKeymap>
        <KeymapItem><KeymapIndex>1</KeymapIndex><ButtonList>
        <Button id="0x07"><Assignment id="DISABLE"/></Button></ButtonList></KeymapItem>
        <KeymapItem><KeymapIndex>2</KeymapIndex><ButtonList>
        <Button id="0x01"><Assignment id="CLICK"/></Button>
        <Button id="0x06"><Assignment id="SINGLEKEY"><HID>070009</HID><Modifiers>02</Modifiers></Assignment></Button>
        <Button id="0x07"><Assignment id="SINGLEKEY"><HID>070053</HID><Mod>00004500C5</Mod></Assignment></Button>
        <Button id="0x09"><Assignment id="SCRUP"/></Button></ButtonList>
        <KeyList><Key id="07001E"><Assignment id="SINGLEKEY"><HID>070008</HID></Assignment></Key></KeyList>
        </KeymapItem></Keymap>"#;
    let file = backup(
        dir.path(),
        &[("Profiles/one.xml", &profile(0x003e, "Mouse", body))],
    )?;
    let mut source = Source::read(&file, || false)?;
    assert!(source.archive);
    let row = &mut source.profiles[0];
    assert!(row.supported && !row.selected);
    row.selected = true;
    fs::remove_file(file)?;
    let staged = stage(source, &Library::default())?;
    let lib = &staged.merged.library;
    assert_eq!(lib.products.len(), 1);
    let keys = &lib.products[&0x003e].entries["Desk & work"][0];
    assert_eq!(keys.len(), 3);
    assert_eq!(keys["ScrollRight"].binding.value, 83);
    assert_eq!(keys["ScrollRight"].binding.mods, 0);
    assert_eq!(keys["ScrollLeft"].binding.value, 9);
    assert_eq!(keys["ScrollLeft"].binding.mods, 2);
    assert_eq!(keys["KEY_1"].binding.value, 8);
    Ok(())
}

#[test]
fn loose_profile_never_searches_nearby_files_or_infers_an_m_column() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(
        profile(0x011c, "Keyboard", KEYS)
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    put(root, "one.XML", bytes)?;
    put(root, "Macros/a.xml", V2_MACRO)?;
    let mut source = Source::read(&root.join("one.XML"), || false)?;
    assert!(source.macros.is_empty());
    source.profiles[0].selected = true;
    let staged = stage(source, &Library::default())?;
    let keys = &staged.merged.library.products[&0x011c].entries["Desk & work"][0];
    assert_eq!(keys.len(), 1);
    assert!(keys.contains_key("KEY_A"));
    Ok(())
}

#[test]
fn ambiguous_inputs_never_win_by_file_or_event_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let duplicate_action = r#"<KeyList>
       <Key id="070004"><Assignment id="DISABLE"/></Key>
       <Key id="00070004"><Assignment id="VOLUMEUP"/></Key>
       <Key id="070005"><Assignment id="SINGLEKEY"><HID>070006</HID><Modifiers>01</Modifiers><Modifiers>02</Modifiers></Assignment></Key>
       <Key id="070006"><Assignment id="MACRO"><UUID>F2B45A87-1647-4AE1-BA8C-6E536A8F9502</UUID><Playback>ONCE</Playback></Assignment></Key>
       <Key id="070007"><Assignment id="SINGLEKEY"><HID>070009</HID><Path>unknown</Path></Assignment></Key>
       <Key id="070008"><Assignment id="SINGLEKEY"><HID>0C00E9</HID></Assignment></Key>
       <Key id="07000A"><Assignment id="SINGLEKEY"><HID>0700FF</HID></Assignment></Key>
      <Key id="070009"><Assignment id="SINGLEKEY"><HID>070006</HID><Modifiers>0100</Modifiers></Assignment></Key>
    </KeyList>"#;
    put(
        dir.path(),
        "Profiles/one.xml",
        profile(0x011a, "Keyboard", duplicate_action),
    )?;
    put(dir.path(), "Macros/a.xml", V2_MACRO)?;
    // Even a broken duplicate and braces around a UUID must block a guess.
    put(
        dir.path(),
        "Macros/b.xml",
        V2_MACRO
            .replace("Tap", "Broken")
            .replace("<UUID>", "<UUID>{")
            .replace("</UUID>", "}</UUID>")
            .replace("KEYBOARD", "UNKNOWN"),
    )?;
    let mut source = Source::read(dir.path(), || false)?;
    assert_eq!(source.macros.len(), 1);
    let item = &mut source.profiles[0];
    assert!(!item.supported && item.skipped == 8);
    item.selected = true;
    assert!(stage(source, &Library::default()).is_err());
    Ok(())
}

#[test]
fn a_malformed_or_mixed_source_never_borrows_another_account() -> Result<()> {
    let file = profile(0x011a, "Keyboard", KEYS);
    for bad in [
        file.replace("5426", "7"),
        file.replace("Keyboard", "Mouse"),
        file.replace("<PID>", "<PID>283</PID><PID>"),
        file.replace("<Profile>", "<Profile><ProfileId>also-v3</ProfileId>"),
        file.replace(
            "<Profile>",
            "<!DOCTYPE Profile SYSTEM 'urn:example'><Profile>",
        ),
        file.replace(
            "<UUID>",
            "<UUID>00000000-0000-0000-0000-000000000000</UUID><UUID>",
        ),
        file.replace("<KeyList>", "<KeyList/><KeyList>"),
        V2_MACRO.to_owned(),
    ] {
        let dir = tempfile::tempdir()?;
        put(dir.path(), "one.xml", bad)?;
        assert!(Source::read(&dir.path().join("one.xml"), || false).is_err());
    }
    let root = tempfile::tempdir()?;
    put(root.path(), "Devices/Keyboard/Profiles/one.xml", file)?;
    put(root.path(), "Devices/600/Profiles/other.xml", PROFILE)?;
    assert!(Source::read(root.path(), || false).is_err());
    Ok(())
}

#[test]
fn active_key_pages_are_exact_and_do_not_merge_unknown_pages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pages = r#"<DKMPages><PageActive>2</PageActive>
        <Page><PageIndex>1</PageIndex><DKMList><DKM id="DKMM1"><Assignment id="VOLUMEUP"/></DKM></DKMList></Page>
        <Page><PageIndex>2</PageIndex><DKMList><DKM id="DKMM1"><Assignment id="VOLUMEDOWN"/></DKM></DKMList></Page>
        </DKMPages>"#;
    let path = dir.path().join("Profiles");
    put(&path, "one.xml", profile(0x011b, "Keyboard", pages))?;
    let mut src = Source::read(&path, || false)?;
    let item = &mut src.profiles[0];
    assert!(item.supported && !item.omitted.is_empty());
    item.selected = true;
    let staged = stage(src, &Library::default())?;
    let keys = &staged.merged.library.products[&0x011b].entries["Desk & work"][0];
    assert_eq!(keys["DKM_M_01"].binding.value, 0xea);
    for invalid in [
        pages.replace("PageIndex>1", "PageIndex>2"),
        pages.replace("<PageActive>2</PageActive>", ""),
        pages.replace("PageActive>2", "PageActive>3"),
    ] {
        put(&path, "one.xml", profile(0x011b, "Keyboard", &invalid))?;
        let source = Source::read(&path, || false)?;
        assert!(!source.profiles[0].supported);
    }
    Ok(())
}

#[test]
fn a_legacy_macro_cannot_resolve_a_v3_namesake() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = profile(0x011b, "Keyboard", KEYS);
    let v3 = MACRO.replace("child", "f2b45a87-1647-4ae1-ba8c-6e536a8f9502");
    let archive = backup(
        dir.path(),
        &[("Profiles/one.xml", &file), ("Macros/a.xml", &v3)],
    )?;
    let mut src = Source::read(&archive, || false)?;
    assert!(src.macros.is_empty());
    src.profiles[0].selected = true;
    let staged = stage(src, &Library::default())?;
    let lib = &staged.merged.library;
    assert!(!lib.products[&0x011b].entries["Desk & work"][0].contains_key("DKM_M_01"));
    assert!(lib.macros.is_empty());
    Ok(())
}

#[test]
fn legacy_inputs_follow_each_registered_editor_and_actual_button_ids() -> Result<()> {
    use crate::product::defaults;
    let mut covered = BTreeSet::new();
    for p in PRODUCTS
        .values()
        .filter(|p| can_import(p) && p.can_assign())
    {
        let mut expected = BTreeMap::new();
        let mut rows = String::new();
        for key in &p.layout().buttons {
            let (tag, code, hid) = match (p.family, key.input.as_str()) {
                ("Mouse", "ScrollLeft" | "RepeatScrollLeft") => ("Button", "0x06", 9),
                ("Mouse", "ScrollRight" | "RepeatScrollRight") => ("Button", "0x07", 10),
                ("Keyboard" | "Laptop" | "Keypad", "KEY_A") => ("Key", "070004", 11),
                _ => continue,
            };
            if !key.layer_editable(p, false)
                || !defaults::allows_extra(
                    p,
                    &key.id,
                    false,
                    &Binding {
                        value: hid,
                        ..Binding::default()
                    },
                )
            {
                continue;
            }
            expected.insert(&key.id, hid);
            rows.push_str(&format!(r#"<{tag} id="{code}"><Assignment id="SINGLEKEY"><HID>07{hid:04X}</HID></Assignment></{tag}>"#));
        }
        if expected.is_empty() {
            continue;
        }
        let list = if p.family == "Mouse" {
            "ButtonList"
        } else {
            "KeyList"
        };
        let xml = profile(p.pid, p.family, &format!("<{list}>{rows}</{list}>"));
        let doc = doc::parse(&xml)?;
        let mut item = super::super::synapse2::profile(doc.root_element(), &mut 0)?;
        assert_eq!(item.skipped, 0, "{:04X}", p.pid);
        assert!(item.supported, "{:04X}", p.pid);
        item.selected = true;
        let source = Source {
            profiles: vec![item],
            synapse2: true,
            ..Source::default()
        };
        let result =
            stage(source, &Library::default()).with_context(|| format!("{:04X}", p.pid))?;
        let set = &result.merged.library.products[&p.model];
        assert!(set.onboard.is_empty());
        let keys = &set.entries["Desk & work"][0];
        assert_eq!(keys.len(), expected.len(), "{:04X}", p.pid);
        for (key, hid) in expected {
            assert_eq!(keys[key].binding.value, hid, "{:04X} {key}", p.pid);
        }
        covered.insert(p.family);
    }
    assert!(covered.contains("Keyboard") && covered.contains("Mouse"));
    Ok(())
}

#[test]
fn a_duplicate_field_cannot_choose_a_different_macro_or_event() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    put(
        root,
        "Devices/Keyboard/Profiles/one.xml",
        profile(0x011b, "Keyboard", KEYS),
    )?;
    put(root, "Macros/a.xml", V2_MACRO)?;
    put(
        root,
        "Macros/b.xml",
        V2_MACRO.replace(
            "<UUID>",
            "<UUID>844B7445-1C5C-4101-BCB4-E8848022AC72</UUID><UUID>",
        ),
    )?;
    put(
        root,
        "Macros/c.xml",
        V2_MACRO
            .replace("Tap", "Broken")
            .replace("F2B4", "BEEF")
            .replace("<HID>", "<HID>070006</HID><HID>"),
    )?;
    let mut source = Source::read(root, || false)?;
    assert_eq!(source.macros.len(), 1);
    source.profiles[0].selected = true;
    let staged = stage(source, &Library::default())?;
    let lib = &staged.merged.library;
    assert!(lib.macros.is_empty());
    let keys = &lib.products[&0x011b].entries["Desk & work"][0];
    assert!(!keys.contains_key("DKM_M_01"));
    assert!(keys.contains_key("KEY_A"));
    Ok(())
}
