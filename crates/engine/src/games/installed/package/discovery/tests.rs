//! Synthetic package registration, with no access to the real app catalog.
use super::*;
use crate::games::{Game, installed::tests::temp};
use std::fs;

const FAMILY: &str = "Fixture.Collection_8abcdefgh1234";
const NAME: &str = "Fixture.Collection_1.2.3.4_x64__8abcdefgh1234";
const APPS: &str = r#"<Application Id="One" Executable="Bin\One.exe"/>
    <Application Id="Two" Executable="Bin\Two.exe"/>"#;

fn manifest(apps: &str) -> String {
    format!(
        r#"<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">
        <Identity Name="Fixture.Collection" Version="1.2.3.4" Publisher="CN=Mock"/>
        <Applications>{apps}</Applications>
    </Package>"#
    )
}
fn fixture(root: &std::path::Path, apps: &str) -> anyhow::Result<Registration> {
    let folder = root.join(NAME);
    fs::create_dir_all(folder.join("Bin"))?;
    for leaf in ["One.exe", "Two.exe", "Launcher.exe", "Uninstall.exe"] {
        fs::write(folder.join("Bin").join(leaf), b"MZfixture")?;
    }
    fs::write(folder.join("AppxManifest.xml"), manifest(apps))?;
    Ok(Registration {
        folder,
        family: FAMILY.into(),
        full_name: NAME.into(),
        publisher: "CN=Mock".into(),
        entries: ["One", "Two"]
            .into_iter()
            .map(|id| (format!("{FAMILY}!{id}"), "Same title".into()))
            .collect(),
    })
}

fn collect(registration: Registration) -> Vec<Install> {
    let mut results = Results::default();
    registration.collect(&mut results);
    results.finish();
    results.games
}

#[test]
fn declared_executables_have_distinct_aumids_and_do_not_follow_updates() -> anyhow::Result<()> {
    let (_dir, root) = temp()?;
    let picks = collect(fixture(&root, APPS)?);
    assert_eq!(picks.len(), 2);
    let updated = NAME.replace("1.2.3.4", "1.2.3.5");
    for (pick, app) in picks.iter().zip(["One", "Two"]) {
        let Identity::Windows(package) = &pick.identity else {
            panic!("missing registration")
        };
        let program = root.join(NAME).join("Bin").join(format!("{app}.exe"));
        let other = root.join(&updated).join("Bin").join(format!("{app}.exe"));
        assert_eq!(pick.executable, Some(program.clone()));
        assert_eq!(package.aumid, format!("{FAMILY}!{app}"));
        assert!(package.identifies(&program));
        assert!(!package.identifies(&other));
        let name = program.file_name().unwrap().to_str().unwrap();
        let original = Game {
            package: Some(package.clone()),
            program: Some(program.clone()),
            local_approval: Some([14; 32]),
            ..Game::new_link()
        };
        assert!(original.matches_focus(name, &program));
        assert!(!original.matches_focus(name, &other));
        let mut changed = original.clone();
        changed.program = Some(other);
        assert!(!changed.valid(name));
        changed.package.as_mut().unwrap().full_name = updated.clone();
        assert!(changed.valid(name));
        changed.retain_approval(Some(&original));
        assert!(changed.local_approval.is_none());
        let mut same_path = original.clone();
        same_path.package.as_mut().unwrap().aumid.push('X');
        same_path.retain_approval(Some(&original));
        assert!(same_path.local_approval.is_none());
        let mut ordinary = original.clone();
        ordinary.target(name)?;
        assert!(ordinary.package.is_none() && ordinary.program.is_none());
        assert!(ordinary.local_approval.is_none());
        ordinary.retain_approval(Some(&original));
        assert!(ordinary.local_approval.is_none());
    }
    Ok(())
}

#[test]
fn ambiguous_or_launcher_entries_are_folder_choices_only() -> anyhow::Result<()> {
    let (_dir, root) = temp()?;
    for apps in [
        APPS.replace("Two.exe", "One.exe"),
        APPS.replace("One.exe", "Launcher.exe")
            .replace("Two.exe", "Launcher.exe"),
        APPS.replace("Executable=", r#"Parameters="--mode" Executable="#),
    ] {
        let picks = collect(fixture(&root, &apps)?);
        assert_eq!(picks.len(), 2);
        assert!(picks.iter().all(|p| p.executable.is_none()));
    }
    let mut ambiguous = fixture(&root, APPS)?;
    ambiguous.entries.push(ambiguous.entries[0].clone());
    let picks = collect(ambiguous);
    assert_eq!(picks.len(), 1);
    assert!(picks[0].executable.as_ref().unwrap().ends_with("Two.exe"));
    let mut mutable = fixture(&root, APPS)?;
    mutable.folder = root.join("Mutable");
    fs::create_dir_all(mutable.folder.join("Bin"))?;
    fs::write(mutable.folder.join("AppxManifest.xml"), manifest(APPS))?;
    fs::write(mutable.folder.join("Bin/One.exe"), b"MZfixture")?;
    let picks = collect(mutable);
    assert_eq!(picks.len(), 1);
    assert!(picks[0].executable.is_none());
    Ok(())
}

#[test]
fn conflicting_registration_extensions_arguments_and_uninstallers_are_ignored() -> anyhow::Result<()>
{
    let (_dir, root) = temp()?;
    for field in ["publisher", "family", "version", "application"] {
        let mut bad = fixture(&root, APPS)?;
        match field {
            "publisher" => bad.publisher.push('X'),
            "family" => bad.family.push('X'),
            "version" => bad.full_name = NAME.replace("1.2.3.4", "1.2.3.5"),
            _ => bad.entries.iter_mut().for_each(|(id, _)| id.push('X')),
        }
        assert!(collect(bad).is_empty(), "{field}");
    }
    for bad in [
        "..\\One.exe",
        "/Bin/One.exe",
        "C:\\Bin\\One.exe",
        "Bin/./One.exe",
        "Bin\\One.exe --flag",
        "Bin/Uninstall.exe",
        "Missing.exe",
    ] {
        let xml = format!(r#"<Application Id="One" Executable="{bad}"/>"#);
        assert!(collect(fixture(&root, &xml)?).is_empty(), "{bad}");
    }
    for bad in [
        APPS.replace("Two\"", "One\""),
        format!("<Extensions>{APPS}</Extensions>"),
    ] {
        assert!(collect(fixture(&root, &bad)?).is_empty());
    }
    #[cfg(unix)]
    {
        let package = fixture(
            &root,
            r#"<Application Id="One" Executable="Link/One.exe"/>"#,
        )?;
        std::os::unix::fs::symlink(package.folder.join("Bin"), package.folder.join("Link"))?;
        assert!(collect(package).is_empty());
    }
    Ok(())
}

#[test]
fn conflicting_package_paths_also_require_review_for_the_other_claimant() -> anyhow::Result<()> {
    let (_dir, root) = temp()?;
    let package = fixture(&root, APPS)?;
    fs::write(
        package.folder.join("MicrosoftGame.config"),
        r#"<Game configVersion="1">
           <Identity Name="Fixture.Collection" Publisher="CN=Mock" Version="1.2.3.4"/>
           <ExecutableList>
             <Executable Name="Bin/Two.exe" Id="One" TargetDeviceFamily="PC"/>
             <Executable Name="Bin/Two.exe" Id="Two" TargetDeviceFamily="PC"/>
           </ExecutableList>
         </Game>"#,
    )?;
    let picks = collect(package);
    assert_eq!(picks.len(), 2);
    assert!(picks.iter().all(|p| p.executable.is_none()));
    Ok(())
}

#[test]
fn game_config_and_appx_must_agree_before_suggesting_a_file() -> anyhow::Result<()> {
    let (_dir, root) = temp()?;
    let config = r#"<Game configVersion="1">
        <Identity Name="Fixture.Collection" Publisher="CN=Mock" Version="1.2.3.4"/>
        <ExecutableList><Executable Name="Bin\One.exe" Id="One" TargetDeviceFamily="PC"/></ExecutableList>
    </Game>"#;
    for (filename, direct) in [("One.exe", true), ("Two.exe", false)] {
        let mut package = fixture(&root, APPS)?;
        package.entries.truncate(1);
        fs::write(
            package.folder.join("MicrosoftGame.config"),
            config.replace("One.exe", filename),
        )?;
        let picks = collect(package);
        assert_eq!(picks.len(), 1);
        assert_eq!(picks[0].executable.is_some(), direct);
    }
    Ok(())
}
