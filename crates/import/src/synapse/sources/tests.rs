use super::*;
use std::fs;

#[test]
fn folders_are_bounded_to_known_sources_and_skip_stale_ghub_settings() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().to_path_buf();
    for name in [
        "macro.XML",
        "settings.db",
        "settings.json",
        "login.json",
        "custom_macro_list.dat",
        "data.db",
        "macro_list.dat",
        "Macros.json",
        "other.dat",
        "lighting.cuelibrary",
    ] {
        fs::write(path.join(name), b"")?;
    }
    fs::create_dir(path.join("private"))?;
    fs::write(path.join("private/other.xml"), b"")?;
    let files = expand(&[path.clone(), path.join("macro.XML")])?;
    assert_eq!(
        files,
        ["Macros.json", "macro.XML", "macro_list.dat", "settings.db"].map(|p| path.join(p))
    );
    assert_eq!(
        expand(&[path.join("settings.json")])?,
        vec![path.join("settings.json")]
    );
    Ok(())
}

#[test]
fn copied_database_is_never_scanned_as_an_export_directory() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().to_owned();
    fs::write(dir.join("CURRENT"), b"MANIFEST-1")?;
    fs::write(dir.join("hidden.xml"), b"")?;
    assert_eq!(expand(std::slice::from_ref(&dir))?, [dir]);
    Ok(())
}
