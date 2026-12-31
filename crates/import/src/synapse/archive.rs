//! Synapse 2 (.RazerSynapse) and 3 (.synapse3) store XML macros in
//! Macros/ next to unrelated profiles. Never extract archive paths.
use super::{sources::MAX_FILES, store::LIMIT, vendors, xml};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    io::{Cursor, Read},
    path::Path,
};
use zip::ZipArchive;

pub(super) fn read(
    path: &Path,
    bytes: &[u8],
    out: &mut Vec<xml::Record>,
    budget: &mut usize,
) -> Result<()> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).context("Invalid Synapse archive")?;
    ensure!(
        !zip.has_duplicate_names(),
        "Duplicate entries in the Synapse archive"
    );
    ensure!(
        zip.len() <= MAX_FILES,
        "Too many files in the Synapse archive"
    );
    ensure!(
        !zip.has_overlapping_files()?,
        "Overlapping entries in the Synapse archive"
    );
    let synapse3 = path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("synapse3"));
    let scope = path.to_string_lossy();
    let mut names = BTreeSet::new();
    let mut remaining = LIMIT.min(*budget);
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i)?;
        let name = entry.name()?.replace('\\', "/");
        let Some((dir, file)) = name.split_once('/') else {
            continue;
        };
        if !dir.eq_ignore_ascii_case("macros")
            || file.contains('/')
            || !super::is_xml(Path::new(file))
        {
            continue;
        }
        ensure!(
            entry.is_file()
                && !entry.encrypted()
                && !file.contains([':', '\0'])
                && names.insert(file.to_ascii_lowercase()),
            "Invalid or duplicate macro entry"
        );
        let len = entry.size();
        ensure!(
            len <= remaining.min(32 * 1024 * 1024) as u64,
            "Macro archive is too large"
        );
        drop(entry);
        let mut data = Vec::new();
        zip.by_index(i)?.take(len + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 == len, "Incomplete macro entry");
        remaining -= data.len();
        *budget -= data.len();
        let decoded = vendors::text_bytes(data)?;
        let rows = xml::parse_member(&scope, file, &decoded, synapse3).with_context(|| {
            format!(
                "Could not read macro file {}",
                file.chars().take(100).collect::<String>()
            )
        })?;
        ensure!(
            out.len() + rows.len() <= MAX_FILES,
            "Too many macros in one import"
        );
        out.extend(rows);
    }
    ensure!(
        !names.is_empty(),
        "No Macros folder with XML macros in the archive"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    const TAP: &str = "<Macro><Name>Tap</Name><MacroEvents><MacroEvent><Type>1</Type><KeyEvent><Makecode>65</Makecode></KeyEvent></MacroEvent><MacroEvent><Type>1</Type><KeyEvent><Makecode>65</Makecode><State>1</State></KeyEvent></MacroEvent></MacroEvents><Version>4</Version></Macro>";

    fn backup(entries: &[(&str, &str)]) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for &(name, text) in entries {
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(text.as_bytes())?;
        }
        Ok(zip.finish()?.into_inner())
    }

    #[test]
    fn archives_only_import_direct_macro_children_and_charge_for_expansion() -> Result<()> {
        let data = backup(&[
            ("DeviceInfo.xml", "not a macro"),
            ("Profiles/macros.xml", "unrelated"),
            ("Macros/../test.xml", "unrelated"),
            ("Macros/sub/bad.xml", "unrelated"),
            ("Macros\\guid.XML", TAP),
        ])?;
        for name in ["backup.RazerSynapse", "backup.synapse3", "macros.zip"] {
            let mut budget = TAP.len();
            let mut out = Vec::new();
            read(Path::new(name), &data, &mut out, &mut budget)?;
            assert_eq!(budget, 0);
            assert_eq!(xml::resolve(out)?[0].name, "Tap");
        }
        let mut budget = TAP.len() - 1;
        assert!(read(Path::new("test.zip"), &data, &mut vec![], &mut budget).is_err());
        Ok(())
    }

    #[test]
    fn malformed_member_is_named_during_review_but_dtd_is_fatal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("backup.synapse3");
        let read = |text: &str| {
            let data = backup(&[("Macros/Tap.xml", TAP), ("Macros/Broken.xml", text)])?;
            std::fs::write(&path, data)?;
            super::super::read_group(std::slice::from_ref(&path))
        };
        let group = read("<Macro>")?;
        assert_eq!(group.drafts.len(), 1);
        assert_eq!(group.drafts[0].name, "Tap");
        assert_eq!(group.skipped, 1);
        assert!(group.warnings.iter().any(|s| s.contains("Broken.xml")));
        assert!(read("<!DOCTYPE Macro [<!ENTITY broken 'bad'>]><Macro/>").is_err());
        Ok(())
    }

    #[test]
    fn missing_and_ambiguous_entries_are_not_imported() -> Result<()> {
        for data in [
            backup(&[("Profiles/a.xml", TAP)])?,
            backup(&[("Macros/A.xml", TAP), ("Macros/a.xml", TAP)])?,
        ] {
            let mut budget = LIMIT;
            assert!(read(Path::new("test.zip"), &data, &mut vec![], &mut budget).is_err());
        }
        Ok(())
    }
}
