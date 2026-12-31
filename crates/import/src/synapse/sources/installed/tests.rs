use super::*;
use anyhow::Result;
use std::fs;

fn make(root: &Path, list: &[&str]) -> Result<()> {
    for path in list {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, b"only inspect names while discovering sources")?;
    }
    Ok(())
}

#[test]
fn windows_discovery_separates_accounts_versions_and_installed_apps() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    make(
        root,
        &[
            "Razer/Synapse/Accounts/a/Macros/1.xml",
            "Razer/Synapse/Accounts/b/Macros/2.xml",
            "Razer/Razer Central/Accounts/a/Emily3/Macros/1.XML",
            "Razer/Razer Central/Accounts/a/Emily3/Profiles/2.xml",
            "Razer/Razer Synapse3 Data/bak/b/Emily3/Macros/3.xml",
            "LGHUB/settings.db",
            "LGHUB/settings.json",
            "Logitech/Logitech Gaming Software/profiles/f.xml",
            "Logitech/Logitech Gaming Software/Logitech Gaming Software/On-Board Profiles/x/m.dat",
            "Corsair/CUE5/profiles/m.cueprofiledata",
            "Corsair/CUE5/libraries/actions.cuelibrary",
            "Corsair/CUE5/libraries/lights.cuelibrary",
            "SteelSeries/GG/apps/engine/db/database.db",
            "SteelSeries/GG/db/database.db",
            "SteelSeries/SteelSeries Engine 3/db/database.db",
            "SteelSeries/SteelSeries Engine/SS.db",
            "ROCCAT/SWARM/macro/macro_list.dat",
            "Turtle Beach/Swarm II/Macro/macro_list.dat",
            "Glorious Core/datastore/Macros.json",
            "Glorious Core/userdata/local/data/MacroDB.db",
            "Glorious Core/userdata/other/data/MacroDB.db",
        ],
    )?;
    let mut all = Sources::default();
    let user = Some(OsStr::new("local"));
    all.program_data(root, user);
    all.logitech(root, false);
    all.roaming(root, user);
    assert_eq!(all.0.len(), 15, "{:?}", all.0);
    assert_eq!(
        all.0
            .iter()
            .filter(|s| s.title.starts_with("Synapse 2"))
            .count(),
        2
    );
    assert_eq!(
        all.0
            .iter()
            .find(|s| s.title.starts_with("Corsair"))
            .unwrap()
            .paths
            .len(),
        2
    );
    assert_eq!(all.0.iter().map(|s| s.paths.len()).sum::<usize>(), 16);
    for file in all.0.iter().flat_map(|s| &s.paths) {
        assert!(
            !file.ends_with("lights.cuelibrary")
                && !file.ends_with("settings.json")
                && !file.ends_with("other/data/MacroDB.db")
                && !file.ends_with("GG/db/database.db")
        );
        assert!(super::super::accepts(file));
    }
    let mut unsafe_names = Sources::default();
    for invalid in ["..", "local/../other", "other/", "/other"] {
        unsafe_names.core_legacy(root, Some(OsStr::new(invalid)), "unsafe");
    }
    assert!(unsafe_names.0.is_empty());
    Ok(())
}

#[test]
fn dashboard_cache_and_database_are_checked_independently_for_both_origins() -> Result<()> {
    for mac in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let db = root.join(if mac {
            crate::synapse::MAC_STORE_PATH
        } else {
            crate::synapse::STORE_PATH
        });
        let cache = db
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("Service Worker/CacheStorage");
        fs::create_dir_all(&cache)?;
        assert_eq!(app_cache(root, mac), Some(cache));
        assert!(app_cache(root, !mac).is_none());
        assert!(app_engine(root, mac).is_none());
        fs::create_dir_all(&db)?;
        assert!(app_engine(root, mac).is_none());
        make(&db, &["CURRENT"])?;
        assert_eq!(app_engine(root, mac), Some(db));
        assert!(app_engine(root, !mac).is_none());
        assert!(app_engine(Path::new("relative"), mac).is_none());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn both_app_engine_origins_skip_redirected_default_profiles() -> Result<()> {
    use std::os::unix::fs::symlink;
    for mac in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let db = root.join(if mac {
            crate::synapse::MAC_STORE_PATH
        } else {
            crate::synapse::STORE_PATH
        });
        let profile = db.parent().unwrap().parent().unwrap();
        let other = root.join("elsewhere");
        fs::create_dir_all(profile.parent().unwrap())?;
        fs::create_dir_all(other.join("Service Worker/CacheStorage"))?;
        make(&other.join(db.strip_prefix(profile)?), &["CURRENT"])?;
        symlink(&other, profile)?;
        assert!(app_engine(root, mac).is_none());
        assert!(app_cache(root, mac).is_none());
    }
    Ok(())
}

#[test]
fn mac_and_windows_app_engine_discovery_use_different_exact_origins() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let browser = "Razer/RazerAppEngine/User Data/Default/IndexedDB";
    let native = root.join("Library/Application Support").join(browser);
    let mac = native.join("https_apps-mac.razer.com_0.indexeddb.leveldb");
    let windows = root
        .join(browser)
        .join("https_apps.razer.com_0.indexeddb.leveldb");
    assert_eq!(crate::synapse::app_engine_label(&mac), "Synapse 4 · macOS");
    assert_eq!(
        crate::synapse::app_engine_label(&windows),
        "Synapse 4 · Windows"
    );
    assert_eq!(
        crate::synapse::app_engine_label(&root.join("Copy")),
        "Synapse 4"
    );
    fs::create_dir_all(&mac)?;
    fs::create_dir_all(&windows)?;
    make(
        &native,
        &[
            "https_apps.razer.com_0.indexeddb.leveldb/CURRENT",
            "https_apps-mac.razer.com_0.indexeddb.blob/CURRENT",
            "https_apps-mac.razer.com_0.indexeddb.leveldb/LOG",
        ],
    )?;
    let mut sources = Sources::default();
    sources.synapse4(root, true);
    sources.synapse4(root, false);
    assert!(sources.0.is_empty());
    make(&mac, &["CURRENT"])?;
    make(&windows, &["CURRENT"])?;
    sources.synapse4(root, true);
    sources.synapse4(root, false);
    sources.synapse4(root, true);
    assert_eq!(sources.0.len(), 2);
    assert_eq!(sources.0[0].title, "Synapse 4 · macOS");
    assert_eq!(sources.0[0].paths, [mac]);
    assert_eq!(sources.0[1].paths, [windows]);
    assert!(app_engine(Path::new("relative"), true).is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn mac_app_engine_skips_linked_account_roots_and_markers() -> Result<()> {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let db = root.join(crate::synapse::MAC_STORE_PATH);
    fs::create_dir_all(&db)?;
    make(root, &["marker"])?;
    symlink(root.join("marker"), db.join("CURRENT"))?;
    assert!(app_engine(root, true).is_none());
    fs::remove_file(db.join("CURRENT"))?;
    make(&db, &["CURRENT"])?;
    let other = root.join("other");
    fs::create_dir(&other)?;
    symlink(root.join("Library"), other.join("Library"))?;
    assert!(app_engine(&other, true).is_none());
    assert_eq!(app_engine(root, true), Some(db));
    Ok(())
}

#[test]
fn mac_libraries_use_their_actual_data_paths() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    make(
        root,
        &[
            "Logitech/Gaming/profiles/1.xml",
            "Logitech/G-Series Software/m.lgp",
            "lghub/settings.json",
            "SteelSeries GG/apps/engine/data/db/database.db",
            "SteelSeries Engine 3/db/database.db",
            "Corsair/CUE/profiles/m.cueprofiledata",
            "Glorious Core/datastore/Macros.json",
        ],
    )?;
    let mut sources = Sources::default();
    sources.mac_shared(root);
    sources.logitech(root, true);
    sources.roaming(root, None);
    assert_eq!(sources.0.len(), 6);
    assert_eq!(sources.0.iter().map(|s| s.paths.len()).sum::<usize>(), 7);
    Ok(())
}

#[cfg(unix)]
#[test]
fn automatic_discovery_does_not_follow_account_or_macro_links() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    make(root, &["other/Macros/a.xml"])?;
    let accounts = root.join("Razer/Synapse/Accounts");
    fs::create_dir_all(accounts.join("b/Macros"))?;
    std::os::unix::fs::symlink(root.join("other"), accounts.join("a"))?;
    std::os::unix::fs::symlink(
        root.join("other/Macros/a.xml"),
        accounts.join("b/Macros/b.xml"),
    )?;
    let mut sources = Sources::default();
    sources.program_data(root, None);
    assert!(sources.0.is_empty());
    Ok(())
}
