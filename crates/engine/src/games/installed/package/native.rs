//! Read the current user's main package registrations on the scan thread.
//! Neither the package manager nor an app entry is used to launch anything.
use super::discovery::{MAX_APPS, Registration};
use crate::{
    catalog::winrt::Runtime,
    games::installed::{MAX_GAMES, Results},
};
use windows::{
    ApplicationModel::Package,
    Management::Deployment::{PackageManager, PackageTypes},
    core::HSTRING,
};

fn registration(package: &Package) -> windows::core::Result<Option<Registration>> {
    if package.IsFramework()?
        || package.IsResourcePackage()?
        || package.IsBundle()?
        || package.IsOptional()?
        || package.IsStub()?
    {
        return Ok(None);
    }
    let apps = package.GetAppListEntries()?;
    let count = apps.Size()?;
    if count == 0 || count as usize > MAX_APPS {
        return Ok(None);
    }
    let id = package.Id()?;
    let mut entries = Vec::new();
    for index in 0..count {
        let app = apps.GetAt(index)?;
        entries.push((
            app.AppUserModelId()?.to_string(),
            app.DisplayInfo()?.DisplayName()?.to_string(),
        ));
    }
    Ok(Some(Registration {
        folder: package.InstalledPath()?.to_os_string().into(),
        family: id.FamilyName()?.to_string(),
        full_name: id.FullName()?.to_string(),
        publisher: id.Publisher()?.to_string(),
        entries,
    }))
}

pub(in crate::games::installed) fn scan(results: &mut Results) -> anyhow::Result<()> {
    let _runtime = Runtime::enter()?;
    // An empty user SID means only the current user. FindPackages without
    // the SID overload would enumerate other users and require elevation.
    let manager = PackageManager::new()?;
    let packages = manager
        .FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main)?;
    let iter = packages.First()?;
    let mut examined = 0;
    while iter.HasCurrent()? {
        if examined >= MAX_GAMES || results.games.len() >= MAX_GAMES {
            results.truncated = true;
            break;
        }
        examined += 1;
        let package = iter.Current()?;
        // An uninstall or a broken resource in one package must not erase
        // other candidates. Unsupported WinRT contracts affect the scan.
        match registration(&package) {
            Ok(Some(registration)) => registration.collect(results),
            Err(e) if e.code() == windows::Win32::Foundation::E_NOINTERFACE => return Err(e.into()),
            _ => {}
        }
        iter.MoveNext()?;
    }
    Ok(())
}
