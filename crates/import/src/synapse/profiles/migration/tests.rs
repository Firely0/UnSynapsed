//! Generated records and private temporary folders only.
use super::*;
use crate::bindings::Step;
use std::{fs, io::Write};
use zip::{ZipWriter, write::SimpleFileOptions};
mod features;

const KEYBOARD: u16 = 600;

#[test]
fn separate_launch_review_excludes_the_whole_sequence_and_callers_but_not_peers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    put(root, "Macros/parent.xml", CALL)?;
    put(root,"Macros/child.xml","<Macro><Name>Launch</Name><Guid>child</Guid><MacroEvents>
        <MacroEvent><Type>10</Type><Launch><RadioIndex>0</RadioIndex><Content0>example.exe</Content0></Launch></MacroEvent>
        </MacroEvents></Macro>")?;
    let mut utf16 = vec![0xfe, 0xff];
    utf16.extend(
        MACRO
            .replace("child", "other")
            .encode_utf16()
            .flat_map(u16::to_be_bytes),
    );
    put(root, "Macros/other.xml", utf16)?;
    let mut source = Source::read(root, || false)?;
    assert_eq!(source.macros.len(), 1);
    assert_eq!(source.skipped, 2);
    assert_eq!(source.macros[0].sequence.name, "Tap");
    source.macros[0].selected = true;
    let added = stage(source, &Library::default())?;
    assert_eq!(added.merged.library.macros.len(), 1);
    assert_eq!(
        added.merged.library.macros[0].steps,
        [Step::Down(4), Step::Up(4)]
    );
    Ok(())
}

#[test]
fn duplicate_sections_and_oversized_files_do_not_win_by_sort_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    put(root, "Devices/600/Profiles/record.xml", PROFILE)?;
    put(root, "Devices/600/Features/one/mode.xml", MODE)?;
    put(
        root,
        "Devices/600/Features/one/1/copy.xml",
        "<GamingMode><State>Invalid</State></GamingMode>",
    )?;
    put(
        root,
        "LightingPacks/missing.xml",
        "<LightingEffects><Name>Incomplete</Name></LightingEffects>",
    )?;
    let source = Source::read(root, || false)?;
    assert!(!source.profiles[0].supported);
    assert!(!source.profiles[0].omitted.is_empty());
    assert!(source.scenes[0].data.is_none());
    assert_eq!(source.scenes[0].title, "Incomplete");
    fs::File::create(root.join("LightingPacks/large.xml"))?.set_len(4 * 1024 * 1024 + 1)?;
    assert!(Source::read(root, || false).err().unwrap().is::<Capacity>());
    Ok(())
}

#[cfg(unix)]
#[test]
fn ignore_neither_file_nor_directory_symlinks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("Emily3");
    put(&root, "Macros/one.xml", MACRO)?;
    std::os::unix::fs::symlink(root.join("Macros/one.xml"), root.join("Macros/two.xml"))?;
    assert!(Source::read(&root, || false).is_err());
    std::os::unix::fs::symlink(&root, dir.path().join("linked"))?;
    assert!(Source::read(&dir.path().join("linked"), || false).is_err());
    let account = dir.path().join("account");
    fs::create_dir(&account)?;
    std::os::unix::fs::symlink("Emily3", account.join("Emily3"))?;
    let error = Source::read(&account, || false).err().unwrap();
    assert_eq!(
        error.to_string(),
        "The Synapse 3 source contains unsafe or repeated file names."
    );
    Ok(())
}
const INFO: &str = "<Device><Product_ID>600</Product_ID><Type>2</Type></Device>";
const PROFILE: &str = "<Profile><Name>Desk</Name><ProfileId>one</ProfileId></Profile>";
const MODE:&str="<GamingMode><State>GameLaunched</State><DisableAltTabState>1</DisableAltTabState>
    <DisableAltF4State>0</DisableAltF4State><DisableWindowsKeyState>1</DisableWindowsKeyState></GamingMode>";
const MACRO:&str="<Macro><Name>Tap</Name><Guid>child</Guid><MacroEvents>
    <MacroEvent><Type>1</Type><KeyEvent><Makecode>30</Makecode></KeyEvent></MacroEvent>
    <MacroEvent><Type>1</Type><KeyEvent><Makecode>30</Makecode><State>1</State></KeyEvent></MacroEvent>
    </MacroEvents></Macro>";
const CALL: &str = "<Macro><Name>Call</Name><Guid>parent</Guid><MacroEvents>
    <MacroEvent><Type>7</Type><MacroGroup><Guid>child</Guid></MacroGroup></MacroEvent>
    </MacroEvents></Macro>";
const MAPPING:&str="<Mappings><MappingList>
    <Mapping><IsDefault>false</IsDefault><InputType>KeyInput</InputType>
        <KeyInput><HID_Page>7</HID_Page><HID_Id>4</HID_Id></KeyInput>
        <MappingGroup>Macro</MappingGroup><MacroGroup><Id>parent</Id>
        <MacroPlaybackOption>Once</MacroPlaybackOption></MacroGroup></Mapping>
    <Mapping><IsDefault>false</IsDefault><InputType>KeyInput</InputType>
        <KeyInput><HID_Page>7</HID_Page><HID_Id>5</HID_Id></KeyInput>
        <MappingGroup>Profile</MappingGroup><ProfileGroup><ProfileId>two</ProfileId></ProfileGroup></Mapping>
    <Mapping><IsDefault>true</IsDefault></Mapping>
    <Mapping><IsDefault>false</IsDefault><MappingGroup>Launch</MappingGroup></Mapping>
    </MappingList></Mappings>";

fn put(root: &Path, name: &str, data: impl AsRef<[u8]>) -> Result<()> {
    let file = root.join(name);
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, data)?;
    Ok(())
}

fn zip(root: &Path, entries: &[(&str, &str)]) -> Result<std::path::PathBuf> {
    let path = root.join("source.synapse3");
    let mut file = ZipWriter::new(fs::File::create(&path)?);
    for (name, value) in entries {
        file.start_file(*name, SimpleFileOptions::default())?;
        file.write_all(value.as_bytes())?;
    }
    file.finish()?;
    Ok(path)
}

fn stage(source: Source, lib: &Library) -> Result<Staged> {
    source.stage(
        backup::Destination {
            library: lib,
            scenes: &BTreeMap::new(),
            studio: &BTreeMap::new(),
            macro_links: ["Call".into()].into(),
            profile_linked: &|_, name| name == "Desk (2)",
            scene_linked: &|s| s == "Evening",
        },
        || false,
    )
}

fn profile_archive(dir: &Path) -> Result<std::path::PathBuf> {
    zip(
        dir,
        &[
            ("DeviceInfo.xml", INFO),
            ("Profiles/1.xml", PROFILE),
            (
                "Profiles/2.xml",
                "<Profile><Name>Work</Name><ProfileId>two</ProfileId></Profile>",
            ),
            ("Features/one/GamingMode.xml", MODE),
            ("Features/one/Mappings.xml", MAPPING),
            ("Features/two/GamingMode.xml", MODE),
            (
                "Features/one/Private.xml",
                "<FutureFeature><Hidden>value</Hidden></FutureFeature>",
            ),
            ("Macros/Tap.xml", MACRO),
            ("Macros/Call.xml", CALL),
            (
                "Macros/Other.xml",
                &MACRO.replace("Tap", "Unused").replace("child", "third"),
            ),
        ],
    )
}

#[test]
fn archive_is_an_immutable_unselected_snapshot_and_repeated_import_is_stable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let archive = profile_archive(dir.path())?;
    let read = || Source::read(&archive, || false);
    let mut source = read()?;
    assert!(source.archive);
    assert_eq!(source.profiles.len(), 2);
    assert!(source.profiles.iter().all(|p| p.supported && !p.selected));
    assert_eq!(source.profiles[0].omitted, ["FutureFeature"]);
    assert_eq!(source.profiles[0].skipped, 1);
    assert_eq!(source.macros.len(), 3);
    assert!(source.macros.iter().all(|m| !m.selected));
    let mut local = Library::default();
    let set = local.products.entry(KEYBOARD).or_default();
    set.entries.insert("Desk".into(), Default::default());
    set.link_slot(2, None, "Desk".into());
    local.macros.push(Sequence {
        name: "Tap".into(),
        steps: vec![Step::Delay(23)],
    });
    let mut repeat = read()?;
    let mut isolated = read()?;
    fs::remove_file(&archive)?;
    for p in source.profiles.iter_mut().chain(&mut repeat.profiles) {
        p.selected = true;
    }
    let added = stage(source, &local)?;
    let out = &added.merged.library;
    let profiles = &out.products[&KEYBOARD];
    assert_eq!(profiles.selected, "Default");
    assert_eq!(profiles.onboard, local.products[&KEYBOARD].onboard);
    assert_eq!(out.macros.len(), 3, "{:?}", added.warnings);
    let saved = &profiles.entries["Desk (3)"][0]["KEY_A"];
    assert!(saved.binding.kind.is_macro());
    assert_eq!(saved.name.as_deref(), Some("Call (2)"));
    let caller = out.macros.iter().find(|m| m.name == "Call (2)").unwrap();
    assert_eq!(caller.steps, [Step::Macro("Tap (2)".into())]);
    assert!(!out.macros.iter().any(|m| m.name == "Unused"));
    assert_eq!(out.pending_switches.len(), 1);
    assert_eq!(out.pending_switches[0].source.name, "Desk (3)");
    assert_eq!(
        out.pending_switches[0].suggestion.as_ref().unwrap().name,
        "Work"
    );
    assert_eq!(stage(repeat, out)?.merged.library, *out);
    isolated.profiles[0].selected = true;
    let only = stage(isolated, &Library::default())?.merged.library;
    assert_eq!(only.products[&KEYBOARD].entries.len(), 1);
    assert!(only.pending_switches[0].suggestion.is_none());
    Ok(())
}

fn account(root: &Path) -> Result<()> {
    put(root, "Devices/600/Profiles/record.xml", PROFILE)?;
    put(root, "Devices/600/Features/one/1/mode.xml", MODE)?;
    put(
        root,
        "LinkedGames/entry.xml",
        r#"<LinkedGames><GameEntryGUID>entry</GameEntryGUID>
        <LinkedDeviceProfile><Item><Key><unsignedInt>600</unsignedInt></Key>
        <Value><Profile><ProfileId>one</ProfileId></Profile></Value></Item></LinkedDeviceProfile>
        <LinkedDeviceProfileWithSN><Item><Key><Device><Product_ID>600</Product_ID>
            <Serial_Number>private</Serial_Number></Device></Key>
        <Value><Profile><ProfileId>one</ProfileId></Profile></Value></Item></LinkedDeviceProfileWithSN>
        </LinkedGames>"#,
    )?;
    put(
        root,
        "GameSignatureList.xml",
        r#"<GameSignatureList><GameSignatureList><GameSignature>
        <EntryGUID>entry</EntryGUID><DefaultExe>C:\never\read\Editor.exe</DefaultExe>
        <LaunchExe>another.exe</LaunchExe></GameSignature></GameSignatureList></GameSignatureList>"#,
    )?;
    put(root,"LinkedLightPackGames/entry.xml","<LinkedLightPackGames>
        <GameEntryGUID>entry</GameEntryGUID><LinkedLightPack>lights</LinkedLightPack></LinkedLightPackGames>")?;
    let device = "<Device><Product_ID>599</Product_ID><Layout>1</Layout><Vendor_ID>5426</Vendor_ID></Device>";
    put(root,"LightingPacks/night.xml",format!(
        "<LightingEffects><Mode>advanced</Mode><Version>3</Version><Name>Evening</Name><Guid>lights</Guid>
        <Devices>{device}</Devices><EffectLayers><EffectLayer><GroupId/><Effect>static</Effect>
        <Name>One</Name><Visible>true</Visible><Alpha>100</Alpha><Regions><EffectRegion>
        <Cells><Item><Key>{device}</Key><Value><ArrayOfDeviceCell><DeviceCell><Row>0</Row><Col>0</Col>
        <LedId>99999</LedId></DeviceCell></ArrayOfDeviceCell></Value></Item></Cells>
        <Colors><RzColor><Red>255</Red></RzColor></Colors></EffectRegion></Regions>
        </EffectLayer></EffectLayers></LightingEffects>"))?;
    Ok(())
}

#[test]
fn one_account_stages_only_the_basename_with_resolved_local_destinations() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("account");
    account(&root.join("Emily3"))?;
    account(&dir.path().join("other/Emily3"))?;
    assert!(Source::read(dir.path(), || false).is_err());
    let mut source = Source::read(&root, || false)?;
    assert!(!source.archive);
    assert_eq!(source.scenes.len(), 1);
    assert!(!source.scenes[0].selected);
    assert_eq!(source.games.len(), 1);
    assert_eq!(source.games[0].profiles, [0]);
    assert_eq!(source.games[0].scenes, [0]);
    source.scenes[0].selected = true;
    source.profiles[0].selected = true;
    let mut local = Library::default();
    local
        .products
        .entry(KEYBOARD)
        .or_default()
        .entries
        .insert("Desk".into(), Layers::default());
    let staged = stage(source, &local)?;
    let suggestion = &staged.games[0];
    assert_eq!(suggestion.filename.as_deref(), Some("Editor.exe"));
    assert_eq!(suggestion.profiles[0].name, "Desk (3)");
    assert_eq!(suggestion.scenes, ["Evening (2)"]);
    assert_eq!(suggestion.skipped, 0);
    assert!(staged.merged.new_studio.contains_key("Evening (2)"));
    assert!(!String::from_utf8(serde_json::to_vec(&staged.merged.library)?)?.contains("private"));
    Ok(())
}

#[test]
fn blocked_invalid_and_duplicate_inputs_cannot_become_an_assignment_or_program() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    account(root)?;
    put(root, "Devices/600/Profiles/dup.xml", PROFILE)?;
    put(
        root,
        "Devices/600/Features/one/invalid.xml",
        "<!DOCTYPE e SYSTEM 'urn:example'><Mappings/>",
    )?;
    put(
        root,
        "UserGameList.xml",
        r#"<GameSignatureList><GameSignatureList><GameSignature>
        <EntryGUID>entry</EntryGUID><DefaultExe>other.exe</DefaultExe></GameSignature></GameSignatureList></GameSignatureList>"#,
    )?;
    let source = Source::read(root, || false)?;
    assert!(source.profiles.iter().all(|p| !p.supported));
    assert!(source.games[0].filename.is_none());
    assert!(source.games[0].profiles.is_empty());
    assert_eq!(source.games[0].skipped, 1);
    let archive = zip(root, &[("../DeviceInfo.xml", INFO)])?;
    assert!(Source::read(&archive, || false).is_err());
    let archive = zip(root, &[("DeviceInfo.xml", INFO), ("deviceinfo.XML", INFO)])?;
    assert!(Source::read(&archive, || false).is_err());
    assert!(Source::read(root, || true).is_err());
    assert!(Source::read(Path::new("."), || false).is_err());
    Ok(())
}
