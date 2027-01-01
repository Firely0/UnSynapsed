//! A Mac bundle may contain several games and helpers. Read its declared
//! executable without loading the bundle or searching for a lookalike name.
use super::{MAX_BYTES, clean, folder, fs, ordinary};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

fn declared(bundle: &Path, parse: impl FnOnce(&[u8]) -> Option<String>) -> Option<PathBuf> {
    let contents = bundle.join("Contents");
    let plist = contents.join("Info.plist");
    let directory = contents.join("MacOS");
    if !folder(&directory) || !ordinary(&plist) || !plist.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(plist)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let name = parse(&bytes)?;
    if name.is_empty()
        || name.len() > 255
        || name.contains(['/', '\\', ':'])
        || matches!(name.as_str(), "." | "..")
        || name.chars().any(char::is_control)
    {
        return None;
    }
    let file = directory.join(name);
    (clean(&file) && ordinary(&file) && file.is_file()).then_some(file)
}

#[cfg(target_os = "macos")]
pub(crate) fn binary(bundle: &Path) -> Option<PathBuf> {
    declared(bundle, executable_name)
}

#[cfg(target_os = "macos")]
fn executable_name(bytes: &[u8]) -> Option<String> {
    use objc2_foundation::{
        NSData, NSDictionary, NSPropertyListReadOptions, NSPropertyListSerialization, NSString,
        ns_string,
    };
    // SAFETY: the immutable data owns a copy of the bytes. A null format
    // output is permitted. Check each returned object before using it.
    let root = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &NSData::with_bytes(bytes),
            NSPropertyListReadOptions::Immutable,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let dict = root.downcast::<NSDictionary>().ok()?;
    let value = dict.objectForKey(ns_string!("CFBundleExecutable"))?;
    Some(value.downcast::<NSString>().ok()?.to_string())
}

/// Only the declared local bundle icon, not arbitrary resources or a URL.
#[cfg(target_os = "macos")]
pub(super) fn icon(bundle: &Path) -> Option<PathBuf> {
    use objc2_foundation::{
        NSData, NSDictionary, NSPropertyListReadOptions, NSPropertyListSerialization, NSString,
        ns_string,
    };
    let contents = bundle.join("Contents");
    let plist = contents.join("Info.plist");
    let resources = contents.join("Resources");
    if !folder(&resources) || !ordinary(&plist) || !plist.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(plist)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    // SAFETY: immutable NSData owns the copied bytes; no bundle is loaded.
    let root = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &NSData::with_bytes(&bytes),
            NSPropertyListReadOptions::Immutable,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let dict = root.downcast::<NSDictionary>().ok()?;
    let value = dict.objectForKey(ns_string!("CFBundleIconFile"))?;
    let name = value.downcast::<NSString>().ok()?.to_string();
    if name.is_empty()
        || name.len() > 255
        || name.contains(['/', '\\', ':'])
        || matches!(name.as_str(), "." | "..")
        || name.chars().any(char::is_control)
    {
        return None;
    }
    let mut file = resources.join(name);
    if file.extension().is_none() {
        file.set_extension("icns");
    }
    (clean(&file) && ordinary(&file) && file.is_file()).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_main_can_share_its_directory_with_helpers_but_cannot_escape_it()
    -> anyhow::Result<()> {
        let (_dir, root) = super::super::tests::temp()?;
        let app = root.join("Collection.app");
        let contents = app.join("Contents");
        let programs = contents.join("MacOS");
        fs::create_dir_all(&programs)?;
        let plist = contents.join("Info.plist");
        fs::write(&plist, b"fixture")?;
        fs::write(programs.join("Helper"), [])?;
        fs::write(programs.join("Game Runner"), [])?;
        fs::write(contents.join("Elsewhere"), [])?;
        let pick = |name: &str| declared(&app, |_| Some(name.into()));
        assert_eq!(pick("Game Runner"), Some(programs.join("Game Runner")));
        for name in [
            "",
            ".",
            "..",
            "../Elsewhere",
            "..\\Elsewhere",
            "Other",
            "Helper/../Game Runner",
            "file:Helper",
        ] {
            assert!(pick(name).is_none());
        }
        assert!(declared(&app, |_| None).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(contents.join("Elsewhere"), programs.join("Alias"))?;
            assert!(pick("Alias").is_none());
        }
        fs::write(plist, vec![0; MAX_BYTES as usize + 1])?;
        assert!(pick("Game Runner").is_none());
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn foundation_resolves_xml_and_binary_manifests_without_launching() {
        let xml = b"<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Game Runner</string></dict></plist>";
        // The same synthetic one-entry dictionary as a binary property list.
        let binary = [
            98, 112, 108, 105, 115, 116, 48, 48, 209, 1, 2, 95, 16, 18, 67, 70, 66, 117, 110, 100,
            108, 101, 69, 120, 101, 99, 117, 116, 97, 98, 108, 101, 91, 71, 97, 109, 101, 32, 82,
            117, 110, 110, 101, 114, 8, 11, 32, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 3, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 44,
        ];
        for data in [xml.as_slice(), binary.as_slice()] {
            assert_eq!(executable_name(data).as_deref(), Some("Game Runner"));
        }
        assert!(executable_name(b"<plist><array/></plist>").is_none());
    }
}
