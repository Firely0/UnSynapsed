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
