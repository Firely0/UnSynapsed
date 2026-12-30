//! Exercise setup and the device importer through a complete LevelDB log.
use super::*;
use crate::{catalog::PRODUCTS, model::Library, synapse::profiles};
use serde_json::json;

fn number(out: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn bytes(out: &mut Vec<u8>, data: &[u8]) {
    number(out, data.len());
    out.extend(data);
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

fn key(store: u8, path: &str) -> Vec<u8> {
    let mut k = vec![0, 1, store, 1, 1];
    number(&mut k, path.encode_utf16().count());
    k.extend(utf16(path));
    k
}

#[test]
fn running_out_of_slots_does_not_return_a_partial_selection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let rows = Rows::from([
        (vec![0, 1, 0, 0, 50, 2, 0], (1, utf16("macros"))),
        (key(2, "a"), (2, b"\x01\xff\x0fT".to_vec())),
        (key(2, "b"), (3, b"\x01\xff\x0fA\x02FT$\x00\x02".to_vec())),
    ]);
    let read = |mut budget| {
        documents(
            tmp.path(),
            &rows,
            "macros",
            &mut external::Blobs::new(0),
            &mut budget,
            &mut Vec::new(),
        )
    };
    assert_eq!(read(4 * 32)?, vec![json!(true), json!([false, true])]);
    assert!(
        read(4 * 32 - 1)
            .unwrap_err()
            .is::<crate::synapse::json::TooLarge>()
    );
    let dir = tmp.path().join("test.indexeddb.leveldb");
    database(&dir, false)?;
    let err = capture(&dir, |reader| {
        reader.blobs = external::Blobs::new(0);
        reader.read("macros", &mut Vec::new())
    })
    .unwrap_err();
    assert!(err.is::<crate::synapse::json::TooLarge>());
    Ok(())
}

fn log(data: &[u8]) -> Vec<u8> {
    assert!(data.len() < 32768 - 7);
    let crc = crc32c::crc32c_append(crc32c::crc32c(&[1]), data)
        .rotate_right(15)
        .wrapping_add(0xa282ead8);
    let mut record = crc.to_le_bytes().to_vec();
    record.extend((data.len() as u16).to_le_bytes());
    record.push(1);
    record.extend(data);
    record
}

fn database(dir: &Path, broken: bool) -> Result<()> {
    fs::create_dir(dir)?;
    fs::write(dir.join("CURRENT"), "MANIFEST-000001\n")?;
    fs::write(dir.join("MANIFEST-000001"), log(&[2, 2]))?;
    let mut rows = vec![
        (vec![0, 1, 0, 0, 50, 1, 0], utf16("nodes")),
        (vec![0, 1, 0, 0, 50, 2, 0], utf16("macros")),
    ];
    for i in 0..30 {
        let path = format!("/devices/{i:02}");
        let mut doc = b"\x01\xff\x14\xff\x0foS\x04pathS".to_vec();
        bytes(&mut doc, path.as_bytes());
        doc.extend(b"{\x01");
        rows.push((key(1, &path), doc));
    }
    if broken {
        rows.push((
            key(1, "/devices/bad"),
            b"\x01\xff\x14\x00/devices/".to_vec(),
        ));
    }
    let path = "/account/devices/167/profiles/";
    let mut index = b"\xff\x14\xff\x0foS\x04pathS".to_vec();
    bytes(&mut index, path.as_bytes());
    index.extend(b"S\x06commonoS\x08itemsMapoS\x02idT{\x01{\x01{\x02");
    let mut compressed = vec![1, 255, 17, 2];
    compressed.extend(snap::raw::Encoder::new().compress_vec(&index)?);
    rows.push((key(1, path), compressed));
    let profile = json!({"guid":"id","name":"Test","mappings":[],
        "sidePanelMappings":{"12ButtonSide":[{"inputID":"KEY_2","outputType":"macroGroup",
        "macroGroup":{"guid":"g","macroPlaybackOption":"Once","repeatCount":2}}]}});
    let mut doc = b"\x01\xff\x14\xff\x0foS\x04pathS".to_vec();
    let path = format!("{path}id");
    bytes(&mut doc, path.as_bytes());
    doc.extend(b"S\x06commonoS\x04bodyS");
    bytes(
        &mut doc,
        json!({"payload":profile.to_string()})
            .to_string()
            .as_bytes(),
    );
    doc.extend(b"{\x01{\x02");
    rows.push((key(1, &path), doc));

    // A compressed value stored in Chromium's sibling blob directory.
    let mut blob = vec![255, 17, 2];
    blob.extend(snap::raw::Encoder::new().compress_vec(
        b"\xff\x14\xff\x0foS\x04guidS\x01gS\x04nameS\x05NamedS\x09appEngineoS\x06eventsa\x01I\x00oS\x04typeS\x05delayS\x02msU\x14{\x02@\x01\x01{\x01{\x03"
    )?);
    let file = dir.with_extension("blob").join("1/01/123");
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, &blob)?;
    let mut wrapper = vec![1, 255, 17, 1];
    number(&mut wrapper, blob.len());
    wrapper.push(0);
    rows.push((key(2, "g"), wrapper));
    let mut reference = key(2, "g");
    reference[3] = 3;
    let mut meta = vec![0];
    number(&mut meta, 0x123);
    let mime = "application/vnd.blink-idb-value-wrapper";
    number(&mut meta, mime.len());
    meta.extend(utf16(mime));
    number(&mut meta, blob.len());
    rows.push((reference, meta));

    write_log(dir, "000002.log", 1, rows)
}

fn write_log(dir: &Path, name: &str, seq: u64, rows: Vec<(Vec<u8>, Vec<u8>)>) -> Result<()> {
    let mut batch = seq.to_le_bytes().to_vec();
    batch.extend((rows.len() as u32).to_le_bytes());
    for (k, v) in rows {
        batch.push(1);
        bytes(&mut batch, &k);
        bytes(&mut batch, &v);
    }
    fs::write(dir.join(name), log(&batch))?;
    Ok(())
}

#[test]
fn a_new_log_between_profiles_and_macros_restarts_the_entire_snapshot() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join(crate::synapse::MAC_STORE_PATH);
    fs::create_dir_all(dir.parent().unwrap())?;
    database(&dir, false)?;
    let mut attempts = 0;
    let (observed, name) = capture(&dir, |reader| {
        attempts += 1;
        let profiles = reader.read("nodes", &mut vec![])?;
        if attempts == 1 {
            let mut added = b"\x01\xff\x14\xff\x0foS\x04pathS".to_vec();
            let path = "/other/devices/167/profiles/new";
            bytes(&mut added, path.as_bytes());
            added.extend(b"{\x01");
            let updated = b"\x01\xff\x14\xff\x0foS\x04guidS\x01gS\x04nameS\x05After{\x02".to_vec();
            write_log(
                &dir,
                "000003.log",
                100,
                vec![(key(1, path), added), (key(2, "g"), updated)],
            )?;
        }
        let macros = reader.read("macros", &mut vec![])?;
        let found = profiles
            .iter()
            .any(|v| v["path"] == "/other/devices/167/profiles/new");
        Ok((found, macros[0]["name"].clone()))
    })?;
    assert_eq!(attempts, 2);
    assert!(observed);
    assert_eq!(name, "After");
    Ok(())
}

#[test]
fn linked_blob_replacement_after_the_first_read_invalidates_its_macros() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("copy.indexeddb.leveldb");
    database(&dir, false)?;
    let mut attempts = 0;
    let result = capture(&dir, |reader| {
        attempts += 1;
        let macros = reader.read("macros", &mut vec![])?;
        if attempts == 1 {
            fs::write(dir.with_extension("blob").join("1/01/123"), [0])?;
        }
        reader.read("editorProfiles", &mut vec![])?;
        Ok(macros)
    });
    assert_eq!(attempts, 2);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Incorrect Synapse blob size")
    );
    Ok(())
}

#[test]
fn mac_preview_reuses_its_records_after_the_database_and_blobs_are_gone() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join(crate::synapse::MAC_STORE_PATH);
    fs::create_dir_all(dir.parent().unwrap())?;
    database(&dir, false)?;
    let lib = Library::default();
    let mut preview = profiles::Snapshot::default();
    let (first, _) = preview.preview(Some(&dir), &lib, None, true, true, &Default::default())?;
    assert_eq!(first.macros[0].name, "Named");
    temp.close()?;
    preview
        .installed
        .row_mut(167, 0)
        .unwrap()
        .choice
        .assignments[0]
        .enabled = false;
    let (copy, _) = preview.preview(Some(&dir), &lib, None, true, false, &Default::default())?;
    assert!(copy.macros.is_empty());
    preview
        .installed
        .row_mut(167, 0)
        .unwrap()
        .choice
        .assignments[0]
        .enabled = true;
    assert_eq!(
        preview
            .preview(None, &lib, None, true, true, &Default::default())?
            .0,
        first
    );
    Ok(())
}

#[test]
fn setup_and_device_import_keep_bindings_after_record_31() -> Result<()> {
    for broken in [false, true] {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("test.indexeddb.leveldb");
        database(&dir, broken)?;
        let lib = Library::default();
        for (out, report) in [
            profiles::welcome(&dir, &lib, true, true)?,
            profiles::import(&dir, &lib)?,
            profiles::import_buttons(&dir, &PRODUCTS[&167], &lib)?,
        ] {
            assert_eq!(out.macros.len(), 1);
            assert_eq!(
                out.products[&167].entries["Test"][0]["side-3-KEY_2"]
                    .name
                    .as_deref(),
                Some("Named")
            );
            assert_eq!(
                report.contains("Skipped device profile record 31"),
                broken,
                "{report}"
            );
        }
        let (out, report) = profiles::welcome(&dir, &lib, false, true)?;
        assert_eq!(out.macros.len(), 1);
        assert!(out.products.is_empty() && !report.contains("device profile record"));
    }
    Ok(())
}

#[test]
fn unsynced_index_profile_and_macro_folder_are_imported_together() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("test.indexeddb.leveldb");
    database(&dir, false)?;
    // A later LevelDB batch replaces the entire directory. The old Test
    // profile still exists on disk but only the new entry is in the local index.
    let root = "/account/devices/167/profiles/";
    let mut index = b"\x01\xff\x14\xff\x0foS\x04pathS".to_vec();
    bytes(&mut index, root.as_bytes());
    index.extend(b"S\x06commonoS\x08itemsMapoS\x02idT{\x01{\x01");
    index.extend(b"S\x05localoS\x08itemsMapoS\x03newTS\x02idF{\x02{\x01{\x03");
    let node = |path: &str, payload: Value| {
        let mut row = b"\x01\xff\x14\xff\x0foS\x04pathS".to_vec();
        bytes(&mut row, path.as_bytes());
        row.extend(b"S\x06commono{\x00S\x05localoS\x0bcontentTypeS\x10application/jsonS\x04bodyS");
        bytes(
            &mut row,
            json!({"payload":payload.to_string()})
                .to_string()
                .as_bytes(),
        );
        row.extend(b"{\x02{\x03");
        (key(1, path), row)
    };
    let rows = vec![
        (key(1, root), index),
        node(
            &format!("{root}new"),
            json!({"guid":"new","name":"Offline",
            "sidePanelMappings":{"12ButtonSide":[{"inputID":"KEY_3","outputType":"macroGroup",
            "macroGroup":{"guid":"g","macroPlaybackOption":"Once","repeatCount":1}}]}}),
        ),
        node(
            "/macro/editorProfiles/group",
            json!({"type":"folder","name":"Local",
            "childs":[{"type":"file","guid":"g"}]}),
        ),
    ];
    write_log(&dir, "000003.log", 100, rows)?;
    let lib = Library::default();
    for (out, report) in [
        profiles::welcome(&dir, &lib, true, false)?,
        profiles::import(&dir, &lib)?,
        profiles::import_buttons(&dir, &PRODUCTS[&167], &lib)?,
    ] {
        let profiles = &out.products[&167].entries;
        assert!(!profiles.contains_key("Test"), "{report}");
        assert_eq!(
            profiles["Offline"][0]["side-3-KEY_3"].name.as_deref(),
            Some("Named")
        );
        assert_eq!(out.folders.entries["Named"], ["Local"]);
    }
    Ok(())
}

#[test]
fn missing_or_mismatched_blobs_and_broken_logs_are_reported() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("test.indexeddb.leveldb");
    database(&dir, false)?;
    let file = dir.with_extension("blob").join("1/01/123");
    fs::write(&file, [0])?;
    let error = profiles::import(&dir, &Library::default()).unwrap_err();
    assert!(format!("{error:#}").contains("Incorrect Synapse blob size"));
    fs::remove_file(file)?;
    let error = profiles::welcome(&dir, &Library::default(), false, true).unwrap_err();
    assert!(format!("{error:#}").contains(".indexeddb.blob"));
    let path = dir.join("000002.log");
    let mut data = fs::read(&path)?;
    data[0] ^= 1;
    fs::write(path, data)?;
    let error = profiles::import(&dir, &Library::default()).unwrap_err();
    assert!(format!("{error:#}").contains("checksum failed"));
    Ok(())
}
