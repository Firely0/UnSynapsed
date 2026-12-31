//! Local paths chosen for backup and Synapse 3 migration.
use std::path::Path;

pub(crate) fn existing(path: &Path) -> bool {
    if !unsynapsed_base::storage::local(path) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        checked_components(path, |p| {
            p.symlink_metadata().ok().map(|m| m.file_attributes())
        })
    }
    #[cfg(not(windows))]
    true
}

// Walk from the drive root. Inspecting even just the final component's
// metadata first could already follow a junction in a pasted path.
#[cfg(windows)]
fn checked_components(path: &Path, mut attributes: impl FnMut(&Path) -> Option<u32>) -> bool {
    use std::path::{Component, PathBuf};
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if matches!(component, Component::Normal(_))
            && attributes(&current).is_none_or(|a| a & FILE_ATTRIBUTE_REPARSE_POINT != 0)
        {
            return false;
        }
    }
    true
}

#[cfg(windows)]
#[test]
fn an_intermediate_junction_stops_the_walk_before_any_child_lookup() {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    let selected = Path::new(r"C:\Local copies\Account\Emily3");
    let account = selected.parent().unwrap();
    let regular = FILE_ATTRIBUTE_DIRECTORY;
    assert!(checked_components(selected, |_| Some(regular)));
    for attributes in [None, Some(regular | FILE_ATTRIBUTE_REPARSE_POINT)] {
        assert!(!checked_components(selected, |p| {
            assert_ne!(p, selected);
            if p == account {
                attributes
            } else {
                Some(regular)
            }
        }));
    }
}
