//! Generated Studio XML only. The tests never touch a device or a saved library.
use super::*;
use zip::{ZipWriter, write::SimpleFileOptions};

const RED: &str = "<Colors><RzColor><Red>255</Red></RzColor></Colors>";
const RAMP: &str = "<Colors><RzColor><IsBlank>true</IsBlank><Alpha>0</Alpha></RzColor>\
    <RzColor><Green>194</Green><Blue>8</Blue></RzColor><RzColor/></Colors>\
    <Stops><unsignedInt>0</unsignedInt><unsignedInt>45</unsignedInt><unsignedInt>100</unsignedInt></Stops>";
const KEYBOARD: &str =
    "<Device><Product_ID>599</Product_ID><Layout>1</Layout><Vendor_ID>5426</Vendor_ID></Device>";

fn parse(bytes: &[u8]) -> Result<Vec<Entry>> {
    let mut remaining = LIMIT;
    read(bytes, &mut remaining)
}

fn archive(items: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, xml) in items {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn item(device: &str, ids: &[u16]) -> String {
    let cells: String = ids
        .iter()
        .map(|&id| {
            let [row, col] = id.to_be_bytes();
            format!("<DeviceCell><Row>{row}</Row><Col>{col}</Col><LedId>99999</LedId></DeviceCell>")
        })
        .collect();
    format!(
        "<Item><Key>{device}</Key><Value><ArrayOfDeviceCell>{cells}</ArrayOfDeviceCell></Value></Item>"
    )
}
fn region(items: &str, params: &str) -> String {
    format!("<EffectRegion><Cells>{items}</Cells>{params}</EffectRegion>")
}
fn source(kind: &str, title: &str, group: &str, regions: &str) -> String {
    format!(
        "<EffectLayer><GroupId>{group}</GroupId><Effect>{kind}</Effect><Name>{title}</Name>\
        <Visible>true</Visible><Alpha>100</Alpha><Regions>{regions}</Regions></EffectLayer>"
    )
}
fn xml(devices: &str, layers: &str) -> String {
    format!(
        "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
        <LightingEffects><Mode>advanced</Mode><Version>3</Version><Name>Save &amp; Go</Name>\
        <Devices>{devices}</Devices><EffectLayers>{layers}</EffectLayers></LightingEffects>"
    )
}
fn single(devices: &str, layers: &str) -> Entry {
    let mut entries = profile(xml(devices, layers).as_bytes()).unwrap();
    assert_eq!(entries.len(), 1);
    let entry = entries.pop().unwrap();
    assert!(!entry.selected);
    entry
}
fn solid(ids: &[u16]) -> String {
    source("static", "Base", "", &region(&item(KEYBOARD, ids), RED))
}

#[test]
fn account_export_xml_has_the_archive_limits_and_requires_review() {
    let mut doc = xml(KEYBOARD, &solid(&[0])).into_bytes();
    let entries = crate::studio::exchange::legacy_profile(&doc).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].selected && entries[0].data.is_some());
    doc.resize(MAX_XML as usize + 1, b' ');
    assert!(matches!(legacy_profile(&doc),Err(e) if e.to_string()==TOO_LARGE));
    assert!(legacy_profile(b"<LightingEffects/>").is_err());
    assert!(legacy_profile(&archive(&[("test.xml", "data")])).is_err());
}

#[test]
fn only_chroma_effects_opens_the_archive_and_only_root_profiles_are_read() -> Result<()> {
    let data = xml(KEYBOARD, &solid(&[0, 1]));
    let bytes = archive(&[
        ("A.xml", &data),
        ("Macros/b.xml", &data),
        ("..\\escape.xml", &data),
        ("/override.xml", &data),
        ("one:two.xml", &data),
        ("readme.txt", "ignored"),
        ("B.XML", &data),
    ]);
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("pack.CHROMAEFFECTS");
    fs::write(&path, &bytes)?;
    let entries = open(&path)?;
    assert_eq!(entries.len(), 2);
    for e in entries {
        assert_eq!(e.title, "Save & Go");
        assert!(!e.selected && e.notes.is_empty());
        let d = e.data.unwrap();
        d.validate()?;
        let layer = &d.layers[0];
        assert!(layer.quick.is_none() && layer.projection.is_none());
        assert_eq!(layer.gradient(0), [255, 0, 0]);
        assert_eq!(layer.target, Some(Output::Product(0x257)));
        assert_eq!(layer.pixels.as_ref().unwrap().cells, [0, 1].into());
    }
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    for extension in ["synapse3", "xml", "zip", EXT] {
        let other = path.with_extension(extension);
        fs::write(&other, &bytes)?;
        assert!(open(&other).is_err());
    }
    Ok(())
}

#[test]
fn a_batch_preserves_pack_names_and_timeline_titles_but_never_preselects() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let data = xml(KEYBOARD, &solid(&[0, 1]));
    let mut paths = Vec::new();
    for name in ["day", "damaged", "night"] {
        let path = dir.path().join(format!("{name}.ChromaEffects"));
        let bytes = if name == "damaged" {
            b"PK".to_vec()
        } else {
            archive(&[("a.xml", &data), ("b.xml", &data)])
        };
        fs::write(&path, &bytes)?;
        paths.push(path);
    }
    paths.push(export(
        dir.path(),
        BTreeMap::from([("Backup".into(), Timeline::default())]),
    )?);
    let pack = review(&paths)?;
    assert_eq!(
        pack.sources.keys().copied().collect::<Vec<_>>(),
        [0, 2, 3, 5]
    );
    assert_eq!(pack.sources[&3], "night.ChromaEffects");
    assert_eq!(pack.entries.len(), 6);
    assert_eq!(pack.entries[0].title, "Save & Go");
    assert_eq!(pack.entries[0].data, pack.entries[3].data);
    assert!(pack.entries[0].data.is_some());
    assert!(pack.entries[2].data.is_none() && pack.entries[2].notes.contains(BAD_FILE));
    assert_eq!(pack.entries[5].title, "Backup");
    assert!(pack.entries.iter().all(|e| !e.selected));
    assert!(review(&[]).is_err());
    assert!(review(&vec![paths[0].clone(); MAX_FILES + 1]).is_err());
    paths.push(dir.path().join("wrong.xml"));
    assert!(review(&paths).is_err());
    Ok(())
}

#[test]
fn expanded_xml_budget_spans_separate_archives() {
    let data = xml(KEYBOARD, &solid(&[0, 1]));
    let pack = archive(&[("a.xml", &data)]);
    let mut remaining = 2 * data.len() as u64 - 1;
    assert_eq!(read(&pack, &mut remaining).unwrap().len(), 1);
    assert_eq!(
        read(&pack, &mut remaining).err().unwrap().to_string(),
        TOO_LARGE
    );
}

#[test]
fn archive_checks_size_crc_names_and_xml_structure_before_conversion() {
    let good = xml(KEYBOARD, &solid(&[0]));
    let mut bad_crc = archive(&[("a.xml", &good)]);
    let offset = bad_crc.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
    bad_crc[offset + 16] ^= 1;
    for invalid in [
        bad_crc,
        archive(&[("a.xml", &good), ("A.XML", &good)]),
        archive(&[("nested/a.xml", &good)]),
        archive(&[("x.xml", &" ".repeat(MAX_XML as usize + 1))]),
        b"PK\x03\x04".to_vec(),
    ] {
        assert!(parse(&invalid).is_err());
    }
    let dtd = good.replace(
        "<LightingEffects>",
        "<!DOCTYPE LightingEffects [<!ENTITY e SYSTEM 'urn:fixture'>]><LightingEffects>",
    );
    let stale = good.replace("<Version>3", "<Version>2");
    let duplicate = good.replace("<Mode>", "<Mode>advanced</Mode><Mode>");
    let broken = archive(&[
        ("1.xml", &dtd),
        ("2.xml", &stale),
        ("3.xml", &duplicate),
        ("4.xml", &good),
    ]);
    let rows = parse(&broken).unwrap();
    assert_eq!(rows.len(), 4);
    assert!(
        rows[..3]
            .iter()
            .all(|e| e.data.is_none() && !e.selected && e.notes.contains(BAD_PROFILE))
    );
    assert!(rows[3].data.is_some() && !rows[3].selected);
}

#[test]
fn conflicting_local_zip_headers_reject_the_entire_pack() {
    let good = xml(KEYBOARD, &solid(&[0]));
    let data = archive(&[("a.xml", &good), ("b.xml", &good)]);
    assert_eq!(parse(&data).unwrap().len(), 2);
    assert_eq!(&data[30..35], b"a.xml");
    // Change only the first local header. The central directory and the
    // uncompressed data still agree on the original CRC and lengths.
    for offset in [6, 14, 18, 22, 30] {
        let mut mismatch = data.clone();
        mismatch[offset] ^= 1;
        assert_eq!(parse(&mismatch).err().unwrap().to_string(), BAD_FILE);
    }
}

#[test]
fn xml_attribute_limits_apply_before_tree_construction_and_keep_valid_siblings() {
    let good = xml(KEYBOARD, &solid(&[0])).replace(
        "<LightingEffects>",
        &format!(
            "<LightingEffects xmlns:xsi='urn:example' note=\"a > b{}\">",
            "=".repeat(256)
        ),
    );
    let insert = |extra: &str| good.replace("<Devices>", &format!("{extra}<Devices>"));
    let local = (0..65).map(|i| format!(" a{i}='1'")).collect::<String>();
    let namespaces = (0..64)
        .map(|i| format!("<x xmlns:p{i} = 'urn:example'/>"))
        .collect::<String>();
    let bad = [
        insert(&format!("<x first='>'{local}/>")),
        insert(&"<x a='1'/>".repeat(2048)),
        insert(&namespaces),
    ];
    for xml in &bad {
        assert!(check_markup(xml).is_err());
    }
    let harmless = insert(&format!(
        "<!-- <x{local}/> --><![CDATA[<x{local}/>]]><?note <x{local}/> ?>"
    ));
    assert!(profile(harmless.as_bytes()).is_ok());
    let rows = parse(&archive(&[
        ("local.xml", &bad[0]),
        ("total.xml", &bad[1]),
        ("namespaces.xml", &bad[2]),
        ("good.xml", &good),
    ]))
    .unwrap();
    assert_eq!(rows.len(), 4);
    assert!(
        rows[..3]
            .iter()
            .all(|row| row.data.is_none() && row.notes.contains(BAD_PROFILE))
    );
    assert!(rows[3].data.is_some() && !rows[3].selected);
}

#[test]
fn archive_limits_apply_to_actual_bytes_and_xml_nodes() -> Result<()> {
    let good = xml(KEYBOARD, &solid(&[0]));
    let data = archive(&[("a.xml", &good)]);
    let central = data.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
    for declared in [0, good.len() as u32 - 1, good.len() as u32 + 1] {
        let mut changed = data.clone();
        for offset in [22, central + 24] {
            changed[offset..offset + 4].copy_from_slice(&declared.to_le_bytes());
        }
        assert!(parse(&changed).is_err());
    }
    let mut links = ZipWriter::new(Cursor::new(Vec::new()));
    links.add_symlink("a.xml", "absent.xml", SimpleFileOptions::default())?;
    assert!(parse(&links.finish()?.into_inner()).is_err());
    let names = (0..=MAX_PROFILES)
        .map(|i| format!("{i}.xml"))
        .collect::<Vec<_>>();
    let members = names.iter().map(|n| (n.as_str(), "")).collect::<Vec<_>>();
    assert!(parse(&archive(&members)).is_err());
    let large = " ".repeat(MAX_XML as usize);
    let combined = archive(&[
        ("1.xml", &large),
        ("2.xml", &large),
        ("3.xml", &large),
        ("4.xml", &large),
        ("5.xml", &good),
    ]);
    assert!(combined.len() < LIMIT as usize);
    assert_eq!(parse(&combined).err().unwrap().to_string(), TOO_LARGE);
    let nodes = good.replace(
        "</LightingEffects>",
        &format!("{}</LightingEffects>", "<x/>".repeat(128_000)),
    );
    let dtd = good.replace(
        "<LightingEffects>",
        "<!DOCTYPE LightingEffects SYSTEM 'urn:fixture'><LightingEffects>",
    );
    for bad in [nodes, dtd] {
        assert!(profile(bad.as_bytes()).is_err());
    }
    Ok(())
}

#[test]
fn grouped_layers_retain_visibility_order_opacity_and_wave_parameters() {
    let folder = source("none", "", "Save", "").replace(">true<", ">false<");
    let wave = region(
        &item(KEYBOARD, &[0, 1]),
        &format!(
            "{RAMP}<Angle>270</Angle><Speed>12</Speed><Width>75</Width><Pause>3</Pause>\
          <Split>true</Split><Start>onselectedkeypress</Start><End>after 1 cycle</End><Cycle>1</Cycle>"
        ),
    );
    let layers = [
        solid(&[0]),
        folder,
        source(
            "static",
            "First",
            "Save",
            &region(&item(KEYBOARD, &[1]), RED),
        ),
        source("wave", "Colors", "Save", &wave).replace(">100</Alpha>", ">45</Alpha>"),
    ]
    .concat();
    let e = single(KEYBOARD, &layers);
    assert!(e.notes.contains(effects::ALPHA));
    assert!(e.notes.contains(trigger::INPUT_REVIEW));
    assert_eq!(
        e.data.as_ref().unwrap().layers[0].motion.trigger,
        Some(Trigger::Input {
            keys: trigger::Keys::Selected,
            edge: trigger::Edge::Press,
            stop: trigger::Stop::End
        })
    );
    let t = e.data.unwrap();
    assert_eq!(
        t.layers.iter().map(|l| &*l.name).collect::<Vec<_>>(),
        ["Colors", "First", "Base"]
    );
    assert_eq!(t.folder_range(0), 0..2);
    let l = &t.layers[0];
    assert_eq!(l.folder.as_ref().unwrap().name, "Save");
    assert!(l.visible && !l.enabled() && t.layers[2].enabled());
    assert_eq!((l.opacity, l.angle, l.motion.width), (45, 270, 75));
    assert_eq!(
        (l.motion.speed, l.motion.pause, l.motion.cycles),
        (Some(12), 3000, 1)
    );
    assert_eq!(t.length, 8000);
    assert_eq!(l.blend, Blend::Screen);
    assert!(l.motion.split && l.motion.palette);
    assert_eq!(l.gradient(450), [0, 194, 8]);
    assert_eq!(l.gradient(1000), [0, 0, 0]);
}

#[test]
fn xml_key_modes_survive_offline_and_never_guess_a_missing_input() {
    use trigger::{Edge, Keys, Stop};
    let mouse = KEYBOARD
        .replace("599", "134")
        .replace("<Layout>1</Layout>", "");
    for (start, end, keys, edge, stop) in [
        ("onkeypress", "Never", Keys::Any, Edge::Press, Stop::End),
        (
            "onselectedkeypress",
            "Toggle",
            Keys::Selected,
            Edge::Press,
            Stop::Toggle,
        ),
        (
            "onselectedkeyrelease",
            "Never",
            Keys::Selected,
            Edge::Release,
            Stop::End,
        ),
        (
            "onkeypress",
            "onkeyrelease",
            Keys::Any,
            Edge::Press,
            Stop::Release,
        ),
    ] {
        let params = format!("{RAMP}<Speed>15</Speed><Start>{start}</Start><End>{end}</End>");
        let e = single(
            &mouse,
            &source("wave", "Keys", "", &region(&item(&mouse, &[2]), &params)),
        );
        assert!(!e.selected && e.notes.contains(trigger::INPUT_REVIEW));
        let t = e.data.unwrap();
        assert_eq!(
            t.layers[0].motion.trigger,
            Some(Trigger::Input { keys, edge, stop })
        );
        assert!(t.layers[0].trigger_keys().is_none());
        assert!(!Program::Layers(t).startup_safe(Output::model(134)));
    }
}

#[test]
fn finite_effects_keep_their_repetitions_and_distinct_source_triggers() {
    let light = |id, trigger, count| {
        region(
            &item(KEYBOARD, &[id]),
            &format!(
                "{RAMP}<Speed>15</Speed><Start>{trigger}</Start><End>after 1 cycle</End><Cycle>{count}</Cycle>"
            ),
        )
    };
    let regions = [
        light(0, "auto", 3),
        light(1, "onkeypress", 3),
        light(2, "onkeypress", 3),
    ]
    .concat();
    let entry = single(KEYBOARD, &source("wave", "Repeat", "", &regions));
    let t = entry.data.unwrap();
    assert_eq!(t.layers.len(), 2);
    assert_eq!(t.layers[1].pixels.as_ref().unwrap().cells, [1, 2].into());
    assert_eq!(t.length, 12000);
    assert_eq!(t.layers[1].progress(10000), Some(0.5));
    let long = single(
        KEYBOARD,
        &source("wave", "Long", "", &light(1, "auto", 100)),
    );
    assert!(!long.notes.contains(LONG_CLIP));
    assert_eq!(long.data.unwrap().length, 400000);
    let over = single(
        KEYBOARD,
        &source(
            "wave",
            "Long",
            "",
            &light(1, "auto", 100).replace("<Speed>15</Speed>", "<Speed>1</Speed>"),
        ),
    );
    assert!(over.notes.contains(LONG_CLIP));
    assert_eq!(over.data.unwrap().length, MAX_LENGTH);
}

#[test]
fn a_broken_group_cannot_inherit_a_visible_predecessor() {
    let group = source("none", "", "Save", "");
    let broken = group.replace("<GroupId>", "<GroupId>Save</GroupId><GroupId>");
    let child = source(
        "static",
        "Hidden",
        "Save",
        &region(&item(KEYBOARD, &[0]), RED),
    );
    let base = solid(&[3]).replace("Base", "A&#x202e; &#xA;B");
    let t = single(KEYBOARD, &[base, group, broken, child].concat())
        .data
        .unwrap();
    assert_eq!(t.layers.len(), 1);
    assert_eq!(t.layers[0].name, "A B");
}

#[test]
fn only_equivalent_disjoint_regions_in_the_same_source_layer_combine() {
    let mut regions = String::new();
    for (cell, color) in [
        (0, RED),
        (1, RED),
        (1, RED),
        (2, "<Colors><RzColor/></Colors>"),
        (3, RED),
    ] {
        regions += &region(&item(KEYBOARD, &[cell]), color);
    }
    let layers = [solid(&[4]), source("static", "Base", "", &regions)].concat();
    let t = single(KEYBOARD, &layers).data.unwrap();
    let selections = t
        .layers
        .iter()
        .map(|l| l.pixels.clone().unwrap().cells)
        .collect::<Vec<_>>();
    assert_eq!(
        selections,
        [
            BTreeSet::from([0, 1]),
            [1].into(),
            [2].into(),
            [3].into(),
            [4].into()
        ]
    );
}

#[test]
fn unsupported_or_malformed_regions_never_expand_and_valid_ones_survive() {
    let other = KEYBOARD.replace("599", "65535");
    let base = solid(&[2]);
    let bad_layers = [
        source(
            "ambient",
            "Ambient",
            "",
            &region(&item(KEYBOARD, &[2]), RED),
        ),
        source("static", "Empty", "", &region(&item(KEYBOARD, &[]), RED)),
        source("static", "Unknown", "", &region(&item(&other, &[0]), RED)),
        source(
            "wave",
            "Bad speed",
            "",
            &region(&item(KEYBOARD, &[0]), &format!("{RAMP}<Speed>55</Speed>")),
        ),
        solid(&[1, 0xffff]),
        solid(&[2]).replace("<Row>", "<Row>1</Row><Row>"),
        solid(&[2]).replace("<Visible>true", "<Visible>maybe"),
        solid(&[2]).replace("<GroupId>", "<GroupId>Missing"),
        solid(&[2]).replace("<Red>255", "<Red>256"),
        solid(&[2]).replace("<Red>255</Red>", "<Colour>0xfff</Colour>"),
        solid(&[2]).replace("<Red>255</Red>", "bad"),
        solid(&[2]).replace("static", "sta&#xA;tic"),
    ]
    .concat();
    let unsupported = single(KEYBOARD, &bad_layers);
    assert!(unsupported.data.is_none());
    let mixed = single(KEYBOARD, &(base + &bad_layers));
    assert!(mixed.notes.iter().any(|s| s.contains("ambient")));
    assert!(mixed.notes.iter().any(|s| s.contains("FFFF")));
    let t = mixed.data.unwrap();
    assert_eq!(t.layers.len(), 1);
    assert_eq!(t.layers[0].pixels.as_ref().unwrap().cells, [2].into());
    for invalid in [
        KEYBOARD.repeat(2),
        KEYBOARD.replace("5426", "1"),
        KEYBOARD.replace("<Layout>1", "<Layout>255"),
        KEYBOARD.replace("599", "550"),
    ] {
        assert!(single(&invalid, &solid(&[0])).data.is_none());
    }
}

#[test]
fn media_editions_accept_visual_ids_without_importing_physical_columns() {
    for (pid, layout, edition, cell, accepted) in [
        (0x0228, 2, 128, 0x13, true),
        (0x0228, 2, 128, 0x12, false),
        (0x0228, 4, 129, 0x13, true),
        (0x024e, 1, 133, 0x13, false),
        (0x024e, 1, 133, 0x515, true),
        (0x024e, 12, 129, 0x401, true),
        (0x024e, 1, 131, 0x515, false),
        (0x024e, 5, 129, 0x515, false),
    ] {
        let dev = KEYBOARD
            .replace("599", &pid.to_string())
            .replace("<Layout>1", &format!("<Layout>{layout}"))
            .replace(
                "</Device>",
                &format!("<Edition_ID>{edition}</Edition_ID></Device>"),
            );
        let selection = region(&item(&dev, &[cell]), RED);
        let entry = single(&dev, &source("static", "Media", "", &selection));
        assert_eq!(
            entry.data.is_some(),
            accepted,
            "{pid:04X}.{edition}.{layout} {cell:X}"
        );
        if let Some(t) = entry.data {
            let mask = t.layers[0].pixels.as_ref().unwrap();
            assert_eq!(mask.layout, layout);
            assert_eq!(mask.cells, [cell].into());
        }
    }
}

#[test]
fn late_keyboard_and_mousemat_migrations_and_connection_aliases_are_explicit() {
    for (pid, layout, source_id, expected) in [
        (0x24e, 1, 0x401, 0x400),
        (0x227, 1, 0x400, 0x401),
        (0xc08, 0, 1, 0),
        (0x88, 0, 2, 2),
    ] {
        let dev = KEYBOARD
            .replace("599", &pid.to_string())
            .replace("<Layout>1", &format!("<Layout>{layout}"));
        let region = region(&item(&dev, &[source_id]), RED);
        let entry = single(&dev, &source("static", "OK", "", &region));
        let t = entry.data.unwrap();
        assert_eq!(
            t.layers[0].target,
            Some(Output::Product(PRODUCTS[&pid].model))
        );
        assert_eq!(
            t.layers[0].pixels.as_ref().unwrap().cells,
            [expected].into()
        );
    }
}

#[test]
fn complete_speaker_rings_resolve_by_zone_without_guessing_a_partial_shape() {
    let speaker = KEYBOARD
        .replace("599", "1303")
        .replace("<Layout>1</Layout>", "<RegionId>16</RegionId>");
    let map = layout::find(0x517, 0).unwrap();
    let mut local = map
        .visible()
        .filter(|c| c.region == 17)
        .map(|c| c.id)
        .collect::<Vec<_>>();
    // Both isolated rings use the same local grid. Region 16 is the other
    // side of the combined layout even though these cells line up with 17.
    let full = region(&item(&speaker, &local), RED);
    let t = single(&speaker, &source("static", "Ring", "", &full))
        .data
        .unwrap();
    assert_eq!(t.layers[0].mask, [16].into());
    local.pop();
    let short = region(&item(&speaker, &local), RED);
    assert!(
        single(&speaker, &source("static", "Ring", "", &short))
            .data
            .is_none()
    );
}

#[test]
fn blank_random_reactive_colors_and_named_presets_follow_the_studio_migration() {
    let blank = "<Colors><RzColor><IsBlank>true</IsBlank><Alpha>0</Alpha></RzColor></Colors>";
    let layers = [
        source(
            "reactive",
            "Active",
            "",
            &region(
                &item(KEYBOARD, &[0]),
                &format!("{blank}<RandomColor>true</RandomColor><Duration>short</Duration>"),
            ),
        ),
        source(
            "colorwheel",
            "Wheel",
            "",
            &region(
                &item(KEYBOARD, &[1]),
                &format!("{RAMP}<Speed>60</Speed><Center><px>33</px></Center>"),
            ),
        ),
        source(
            "audiometer",
            "Audio",
            "",
            &region(
                &item(KEYBOARD, &[2]),
                &format!("{RAMP}<BoostLevel>4</BoostLevel>"),
            ),
        ),
    ]
    .concat();
    let e = single(KEYBOARD, &layers);
    let t = e.data.unwrap();
    assert_eq!(t.layers[0].kind, Kind::Audio);
    assert_eq!(t.layers[0].motion.audio_gain(), 400);
    assert!(
        e.notes
            .contains("Audio Meter uses local playback levels and fixed decay.")
    );
    assert_eq!(
        e.notes
            .contains("Audio Meter needs a compatible system audio meter."),
        !crate::meter::AVAILABLE
    );
    assert_eq!(t.layers[1].period(), 6000);
    assert!(t.layers[2].motion.random_color);
    assert_eq!((t.layers[2].opacity, t.layers[2].period()), (100, 2000));
}

#[test]
fn mixed_rotated_wheel_uses_the_first_center_even_when_outside_one_device() {
    let mouse = KEYBOARD
        .replace("599", "134")
        .replace("<Layout>1</Layout>", "");
    let devices = format!("{KEYBOARD}{mouse}");
    let position = |d: &str, x: i32, angle: i32| {
        format!(
            "<Item><Key>{d}</Key><Value><DevPos><X>{x}</X><Y>5</Y><Angle>{angle}</Angle></DevPos></Value></Item>"
        )
    };
    let positions = format!(
        "<DeviceLayout><DevPositions>{}{}</DevPositions></DeviceLayout>",
        position(KEYBOARD, 5, 90),
        position(&mouse, 50, 180)
    );
    let params = format!("{RAMP}<Speed>60</Speed>");
    let controls = "<Direction>1</Direction><Center><px>10.25</px><py>12.5</py></Center>";
    let first = region(&item(KEYBOARD, &[0]), &format!("{params}{controls}"));
    let second = region(
        &item(&mouse, &[2]),
        &format!("{params}<Center><px>100</px><py>5</py></Center>"),
    );
    let doc = xml(
        &devices,
        &source("colorwheel", "Spin", "", &(first + &second)),
    )
    .replace("<EffectLayers>", &format!("{positions}<EffectLayers>"));
    let entry = legacy_profile(doc.as_bytes()).unwrap().remove(0);
    assert!(
        !entry.notes.contains(geometry::CENTER_NOTE)
            && !entry
                .notes
                .contains("Review the direction on rotated devices."),
        "{:?}",
        entry.notes
    );
    let t = entry.data.unwrap();
    assert_eq!(t.layers.len(), 2);
    let k = Output::model(599);
    let m = Output::model(134);
    assert_eq!(t.orientation(k), Orientation::Right);
    assert_eq!(t.orientation(m), Orientation::Inverted);
    assert!(t.extents[&k][1] > t.extents[&k][0]);
    let anchor = t.layers[0].motion.canvas_center.unwrap();
    assert!(
        t.layers
            .iter()
            .all(|l| l.reverse && l.motion.canvas_center == Some(anchor))
    );
    assert!(anchor[0] < t.positions[&m][0] - (t.extents[&m][0] / 2) as i16);
    let invalid = doc.replace("10.25", "NaN");
    let entry = legacy_profile(invalid.as_bytes()).unwrap().remove(0);
    assert!(entry.notes.contains(geometry::CENTER_NOTE));
    assert!(
        entry
            .data
            .unwrap()
            .layers
            .iter()
            .all(|l| l.motion.canvas_center.is_none())
    );
}

#[test]
fn wheel_direction_and_canvas_center_belong_to_the_first_region_of_the_layer() {
    let params = format!("{RAMP}<Speed>60</Speed>");
    let controls = "<Direction>1</Direction><Center><px>52</px><py>57</py></Center>";
    let left = region(&item(KEYBOARD, &[0]), &format!("{params}{controls}"));
    let right = region(&item(KEYBOARD, &[1]), &params);
    for (regions, reverse) in [(left.clone() + &right, true), (right + &left, false)] {
        let e = single(KEYBOARD, &source("colorwheel", "Wheel", "", &regions));
        let t = e.data.unwrap();
        assert_eq!(t.layers.len(), 2);
        assert!(
            t.layers
                .iter()
                .all(|l| l.reverse == reverse && l.motion.center == [500, 500])
        );
        assert_eq!(
            e.notes
                .contains("Set the effect center on the device canvas."),
            reverse
        );
    }
}

#[test]
fn unverified_xml_tidal_effect_does_not_hide_a_valid_layer() {
    let tidal = source(
        "tidal",
        "Tide",
        "",
        &region(&item(KEYBOARD, &[1]), &format!("{RAMP}<Speed>10</Speed>")),
    );
    const NOTE: &str =
        "Skipped a layer. Studio cannot import Tidal from Synapse 3 XML. Add the layer manually.";
    let skipped = single(KEYBOARD, &tidal);
    assert!(skipped.data.is_none() && !skipped.selected);
    assert!(skipped.notes.contains(NOTE));
    let e = single(KEYBOARD, &(solid(&[0]) + &tidal));
    assert!(!e.selected && e.notes.contains(NOTE));
    let t = e.data.unwrap();
    assert_eq!(t.layers.len(), 1);
    assert_eq!(t.layers[0].kind, Kind::Static);
}

#[test]
fn color_presets_and_uniform_alpha_preserve_the_actual_palette() -> Result<()> {
    let pair = "<Colors><RzColor><Red>255</Red><Alpha>128</Alpha></RzColor>\
        <RzColor><Green>64</Green><Alpha>128</Alpha></RzColor></Colors>";
    let ramp =
        format!("{pair}<Stops><unsignedInt>0</unsignedInt><unsignedInt>100</unsignedInt></Stops>");
    let entry = |kind: &str, params: &str| {
        let region = region(&item(KEYBOARD, &[0]), params);
        single(KEYBOARD, &source(kind, "Colors", "", &region))
    };
    for (kind, params, period, midpoint) in [
        ("fire", pair.to_owned(), 4000, [0, 64, 0]),
        (
            "breathing",
            format!("{pair}<Duration>medium</Duration>"),
            14000,
            [0, 64, 0],
        ),
        ("spectrum", ramp.clone(), 37740, [128, 32, 0]),
        (
            "starlight",
            format!("{ramp}<Density>10</Density>"),
            1700,
            [128, 32, 0],
        ),
        (
            "ripple",
            format!("{ramp}<Speed>10</Speed>"),
            4000,
            [128, 32, 0],
        ),
    ] {
        let e = entry(kind, &params);
        assert!(!e.notes.contains(effects::ALPHA));
        let t = e.data.unwrap();
        let layer = &t.layers[0];
        assert_eq!(
            (layer.opacity, layer.blend, t.length),
            (50, Blend::Normal, period)
        );
        assert_eq!(layer.gradient(0), [255, 0, 0]);
        assert_eq!(layer.gradient(500), midpoint);
        let map = layout::find(0x257, 1).unwrap();
        let cell = map.visible().find(|c| c.id == 0).unwrap();
        t.pixel(period / 2, cell.region, map, cell, 0.)?;
    }
    let bad = ramp.replace("<unsignedInt>100", "<unsignedInt>101");
    assert!(entry("spectrum", &bad).data.is_none());
    Ok(())
}

#[test]
fn oversize_scenes_require_review_and_keep_all_device_regions_in_order() {
    let layers = (0..33)
        .map(|n| solid(&[0]).replace("Base", &format!("Layer {n}")))
        .collect::<String>();
    let file = xml(KEYBOARD, &layers);
    let entries = profile(file.as_bytes()).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .all(|e| !e.selected && e.notes.contains(SPLIT))
    );
    let layer_names = entries
        .iter()
        .rev()
        .flat_map(|e| {
            e.data
                .as_ref()
                .unwrap()
                .layers
                .iter()
                .map(|l| l.name.clone())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        layer_names,
        (0..33)
            .rev()
            .map(|n| format!("Layer {n}"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn split_reviews_keep_device_specific_warnings_on_the_right_part() {
    let offline = KEYBOARD.replace("599", "545");
    let mixed = format!("{KEYBOARD}{offline}");
    let wave = region(&item(&offline, &[1]), &format!("{RAMP}<Speed>15</Speed>"));
    let layers = solid(&[0]).repeat(32) + &source("wave", "Travel", "", &wave);
    let doc = xml(&mixed, &layers);
    let entries = profile(doc.as_bytes()).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|e| !e.selected));
    let offline = entries
        .iter()
        .find(|e| e.data.as_ref().unwrap().layers.len() == 1)
        .unwrap();
    let live = entries
        .iter()
        .find(|e| e.data.as_ref().unwrap().layers.len() == 32)
        .unwrap();
    let warnings = offline.review_notes().take(2).collect::<Vec<_>>();
    assert_eq!(
        warnings,
        [
            SPLIT,
            "BlackWidow Chroma V2 supports offline preview only in Studio."
        ]
    );
    assert!(offline.notes.contains(effects::ALPHA));
    assert_eq!(live.review_notes().collect::<Vec<_>>(), [SPLIT]);
}

fn parse_selection(model: u16, id: u8, ed: u8, cells: &[u16]) -> Entry {
    let dev = KEYBOARD.replace("599", &model.to_string()).replace(
        "<Layout>1",
        &format!("<Edition_ID>{ed}</Edition_ID><Layout>{id}"),
    );
    single(
        &dev,
        &source("static", "Visual", "", &region(&item(&dev, cells), RED)),
    )
}

#[test]
fn reclusa_iso_coalesces_both_apostrophe_records_without_exposing_a_hidden_key() {
    for pid in [0x02f4, 0x02f5] {
        for id in [3, 4, 6] {
            for cells in [&[0x20b][..], &[0x20c], &[0x20b, 0x20c, 0xf]] {
                let t = parse_selection(pid, id, 0, cells).data.unwrap();
                assert_eq!(t.layers[0].target, Some(Output::Product(0x02f4)));
                let selection = t.layers[0].pixels.as_ref().unwrap();
                assert_eq!(selection.layout, id);
                assert_eq!(selection.cells, [0x20b].into());
            }
            assert!(parse_selection(pid, id, 0, &[0xf]).data.is_none());
            assert!(parse_selection(pid, id, 128, &[0x20c]).data.is_none());
            assert!(parse_selection(0x02f6, id, 0, &[0x20c]).data.is_none());
        }
    }
}

#[test]
fn preview_only_maps_keep_exact_keys_and_never_inherit_another_edition() -> Result<()> {
    let entry = parse_selection(0x221, 1, 128, &[1]);
    assert_eq!(entry.notes.len(), 1);
    assert!(
        entry
            .notes
            .contains("BlackWidow Chroma V2 supports offline preview only in Studio.")
    );
    let t = entry.data.unwrap();
    let map = layout::design::find(0x221, 1).unwrap();
    let key = map.visible().find(|c| c.id == 1).unwrap();
    assert_eq!(key.key, Some(0x29)); // Escape
    assert!(key.leds.is_empty());
    let neighbor = map.visible().find(|c| c.id != key.id).unwrap();
    assert_eq!(t.pixel(0, 5, map, key, 0.)?, [255, 0, 0]);
    assert_eq!(t.pixel(0, 5, map, neighbor, 0.)?, [0, 0, 0]);
    let other = layout::design::find(0x221, 12).unwrap();
    let foreign = *other.all().difference(&map.all()).next().unwrap();
    assert!(parse_selection(0x221, 1, 128, &[1, foreign]).data.is_none());
    assert!(parse_selection(0x221, 2, 128, &[1]).data.is_none());
    assert!(parse_selection(0x221, 1, 255, &[1]).data.is_none());
    for (pid, ed) in [(0x021e, 0), (0x0221, 0), (0x0221, 129), (0x025d, 0)] {
        for cells in [&[0x20e][..], &[0x30f], &[0x20e, 0x30f]] {
            let t = parse_selection(pid, 12, ed, cells).data.unwrap();
            assert_eq!(t.layers[0].pixels.as_ref().unwrap().cells, [0x30f].into());
        }
        assert!(parse_selection(pid, 12, 128, &[0x20e]).data.is_none());
    }
    let v2 = parse_selection(0x025d, 12, 0, &[0x16, 0x10e]).data.unwrap();
    assert!(v2.layers[0].preview_only());
    assert_eq!(
        v2.layers[0].pixels.as_ref().unwrap().cells,
        [0x16, 0x10e].into()
    );
    assert!(parse_selection(0x5c, 0, 128, &[0x602]).data.is_none());
    assert!(parse_selection(0x5c, 0, 0, &[0x602]).data.is_some());
    let barracuda = layout::design::find(0x0574, 0).unwrap();
    assert_eq!(
        barracuda.all(),
        [2, 0x103, 0x203, 0x300, 0x301, 0x302].into()
    );
    for ed in [0, 128, 129, 131] {
        let entry = parse_selection(0x0574, 0, ed, &[0x103]);
        assert!(!entry.selected && entry.notes.iter().any(|s| s.ends_with(PREVIEW)));
        let t = entry.data.unwrap();
        for cell in barracuda.visible() {
            let rgb = t.pixel(0, 0, barracuda, cell, 0.)?;
            assert_eq!(
                rgb,
                if cell.id == 0x103 {
                    [255, 0, 0]
                } else {
                    [0; 3]
                }
            );
        }
        // A device offset is not a selection ID in these drawings.
        assert!(parse_selection(0x0574, 0, ed, &[0]).data.is_none());
    }
    assert!(parse_selection(0x0574, 0, 130, &[0x103]).data.is_none());
    assert!(parse_selection(0xc00, 0, 1, &[6]).data.is_some());
    let id = layout::find(0x257, 18)
        .unwrap()
        .visible()
        .next()
        .unwrap()
        .id;
    assert!(parse_selection(0x257, 18, 128, &[id]).data.is_none());
    assert!(parse_selection(0x257, 18, 129, &[id]).data.is_some());

    // Native backups must keep the same preview capability and limitations.
    let dir = tempfile::tempdir()?;
    let path = export(dir.path(), [("Keys".into(), t.clone())].into())?;
    let backup = open(&path)?;
    assert_eq!(backup[0].data.as_ref(), Some(&t));
    assert_eq!(backup[0].notes, entry.notes);
    assert!(!backup[0].selected);
    let path = export(dir.path(), [("Media and Yen".into(), v2.clone())].into())?;
    let backup = open(&path)?;
    assert_eq!(backup[0].data.as_ref(), Some(&v2));
    assert!(
        backup[0]
            .notes
            .contains("Ornata V2 (12) supports offline preview only in Studio.")
    );
    assert!(!backup[0].selected);
    // Older native backups may store an all-zones layer without pixels.
    let mut whole = t;
    whole.layers[0].pixels = None;
    let path = export(dir.path(), [("Whole".into(), whole.clone())].into())?;
    let backup = open(&path)?;
    assert_eq!(backup[0].data.as_ref(), Some(&whole));
    assert_eq!(backup[0].notes, entry.notes);
    assert!(!backup[0].selected);
    Ok(())
}

#[test]
fn accepted_maps_preserve_the_catalog_selection_on_every_layout() {
    let mut mapped = 0;
    for pid in layout::design::models() {
        if crate::catalog::strips::spec(pid).is_some() {
            continue; // Runtime wiring cannot be taken from imported data.
        }
        for (id, map) in layout::design::variants(pid) {
            let edition = [0, 128, 129, 130, 134]
                .into_iter()
                .find(|&ed| editions::accepts(pid, pid, id, ed))
                .unwrap();
            let dev = KEYBOARD
                .replace(
                    "</Device>",
                    &format!("<Edition_ID>{edition}</Edition_ID></Device>"),
                )
                .replace("599", &pid.to_string())
                .replace("<Layout>1", &format!("<Layout>{id}"));
            let ids = map
                .visible()
                .map(|c| c.id + u16::from(pid == 0x0c08))
                .collect::<Vec<_>>();
            let selected = region(&item(&dev, &ids), RED);
            let entry = single(&dev, &source("static", "Whole", "", &selected));
            let t = entry
                .data
                .unwrap_or_else(|| panic!("{pid:04X}/{id}: {:?}", entry.notes));
            let l = &t.layers[0];
            assert_eq!(l.target, Some(Output::model(pid)));
            assert!(l.mask.is_empty());
            if map.individual_lights() && matches!(l.target, Some(Output::Product(_))) {
                let saved = l.pixels.as_ref().unwrap();
                assert_eq!(saved.layout, id);
                assert_eq!(saved.cells, map.all());
            }
            mapped += 1;
        }
    }
    assert!(mapped > 1_000);
}

#[test]
fn studio_grid_positions_and_aliases_resolve_without_serial_numbers_or_handles() {
    let mouse = KEYBOARD
        .replace("599", "134")
        .replace("<Layout>1</Layout>", "");
    let receiver = mouse.replace("134", "136");
    let inventory = format!("{KEYBOARD}{mouse}");
    let items = format!("{}{}", item(KEYBOARD, &[0]), item(&receiver, &[2]));
    let layers = source("static", "A", "", &region(&items, RED));
    let position = |dev: &str, x| {
        format!(
            "<Item><Key>{dev}</Key><Value><DevPos>\
        <X>{x}</X><Y>6</Y><Z>0</Z></DevPos></Value></Item>"
        )
    };
    let positions = format!(
        "<DeviceLayout><DevPositions>{}{}</DevPositions></DeviceLayout>",
        position(KEYBOARD, 10),
        position(&receiver, 40)
    );
    let file =
        xml(&inventory, &layers).replace("<EffectLayers>", &format!("{positions}<EffectLayers>"));
    let rows = profile(file.as_bytes()).unwrap();
    let t = rows[0].data.as_ref().unwrap();
    assert_eq!(t.positions[&Output::Product(0x257)], [-600, 0]);
    assert_eq!(t.positions[&Output::Product(0x86)], [600, 0]);
    let quarter = file.replace("<X>10</X>", "<X>10.25</X>");
    let rows = profile(quarter.as_bytes()).unwrap();
    let t = rows[0].data.as_ref().unwrap();
    assert_eq!(t.positions[&Output::Product(0x257)], [-595, 0]);
    let invalid = file.replace("<X>10</X>", "<X>NaN</X>");
    let rows = profile(invalid.as_bytes()).unwrap();
    assert!(rows[0].notes.contains("Invalid Studio device position"));
    assert!(rows[0].data.as_ref().unwrap().positions.is_empty());
    let missing = file.replace("<X>10</X>", "");
    let rows = profile(missing.as_bytes()).unwrap();
    let t = rows[0].data.as_ref().unwrap();
    assert_eq!(t.positions[&Output::Product(0x257)], [-800, 0]);
    assert_eq!(t.positions[&Output::Product(0x86)], [800, 0]);
    let ambiguous = single(&format!("{inventory}{receiver}"), &layers);
    let t = ambiguous.data.unwrap();
    assert_eq!(t.layers.len(), 1);
    assert_eq!(t.layers[0].target, Some(Output::Product(0x257)));
    assert!(ambiguous.notes.iter().any(|e| e.contains("Ambiguous")));
}

#[test]
fn a_mouse_reactive_overlay_cannot_block_a_supported_base_layer() {
    let mouse = KEYBOARD
        .replace("599", "134")
        .replace("<Layout>1</Layout>", "");
    let cells = layout::find(0x86, 0)
        .unwrap()
        .all()
        .into_iter()
        .collect::<Vec<_>>();
    let light = region(&item(&mouse, &cells), RED);
    let single_layer = source("reactive", "Flash", "", &light);
    let standalone = single(&mouse, &single_layer).data.unwrap();
    assert!(standalone.native_reactive().is_some());
    let combined = single(
        &mouse,
        &(source("static", "Base", "", &light) + &single_layer),
    );
    assert!(combined.notes.iter().any(|n| n.contains("Reactive")));
    assert_eq!(combined.data.unwrap().layers[0].kind, Kind::Static);
}
