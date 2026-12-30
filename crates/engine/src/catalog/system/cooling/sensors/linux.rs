use super::{Sensor, Temperatures, deci};
use std::{fs, path::Path};

pub(super) fn discrete_id(root: &Path) -> Option<u32> {
    discrete_adapter(root).map(|(id, _)| id)
}

pub(super) fn video_bios(root: &Path, gpus: &Path) -> Option<(u32, String)> {
    let (id, address) = discrete_adapter(root)?;
    let info = fs::read_to_string(gpus.join(address).join("information")).ok()?;
    let mut bios = info.lines().filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.trim() == "Video BIOS").then(|| value.trim().to_owned())
    });
    let version = bios.next()?;
    bios.next().is_none().then_some((id, version))
}

fn discrete_adapter(root: &Path) -> Option<(u32, std::ffi::OsString)> {
    let mut found = None;
    for entry in fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        let number = |field: &str| {
            let text = fs::read_to_string(path.join(field)).ok()?;
            u32::from_str_radix(text.trim().strip_prefix("0x")?, 16).ok()
        };
        if number("class")? >> 16 == 3 && number("vendor")? == 0x10de {
            if found.is_some() {
                return None;
            }
            found = Some((number("device")?, path.file_name()?.to_owned()));
        }
    }
    found
}

pub(super) fn sample(sensor: Sensor, root: &Path) -> Temperatures {
    let text = |p: &Path| fs::read_to_string(p).ok().map(|s| s.trim().to_string());
    let mut cpu = None;
    let mut gpu = None;
    let mut gpu_count = 0;
    for entry in fs::read_dir(root).into_iter().flatten().flatten().take(128) {
        let path = entry.path();
        let Some(name) = text(&path.join("name")) else {
            continue;
        };
        let is_cpu = matches!(name.as_str(), "coretemp" | "k10temp");
        if !(is_cpu && sensor.cpu()
            || matches!(name.as_str(), "nvidia" | "nouveau") && sensor.gpu())
        {
            continue;
        }
        let mut hottest = None;
        for item in fs::read_dir(&path)
            .into_iter()
            .flatten()
            .flatten()
            .take(512)
        {
            let n = item.file_name();
            let Some(n) = n.to_str() else { continue };
            let Some(ch) = n.strip_suffix("_input").filter(|n| n.starts_with("temp")) else {
                continue;
            };
            let label = text(&path.join(format!("{ch}_label"))).unwrap_or_default();
            let valid = match name.as_str() {
                "coretemp" => label.starts_with("Package id "),
                "k10temp" => matches!(label.as_str(), "Tctl" | "Tdie"),
                _ => {
                    ch == "temp1" && matches!(label.as_str(), "" | "GPU" | "GPU Core" | "GPU core")
                }
            };
            if valid
                && let Some(n) = text(&item.path())
                    .and_then(|s| s.parse::<i32>().ok())
                    .and_then(|n| deci(f64::from(n) / 1000.))
            {
                hottest = Some(hottest.map_or(n, |prev: u16| prev.max(n)));
            }
        }
        if is_cpu {
            cpu = cpu.max(hottest);
        } else {
            gpu_count += 1;
            gpu = hottest;
        }
    }
    Temperatures {
        cpu,
        gpu: if gpu_count == 1 { gpu } else { None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graphics_firmware_follows_one_matching_display_function() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let gpus = tempfile::tempdir()?;
        for (bus, class) in [("0000:01:00.0", "0x030200"), ("0000:01:00.1", "0x040300")] {
            let p = root.path().join(bus);
            fs::create_dir(&p)?;
            fs::write(p.join("class"), class)?;
            fs::write(p.join("vendor"), "0x10de")?;
            fs::write(p.join("device"), "0x2c19")?;
        }
        let read = || video_bios(root.path(), gpus.path());
        let gpu = gpus.path().join("0000:01:00.0");
        fs::create_dir(&gpu)?;
        let info = gpu.join("information");
        assert_eq!(read(), None);
        fs::write(&info, "Model: Test\nVideo BIOS:  98.03.5c.40.16\n")?;
        assert_eq!(read(), Some((0x2c19, "98.03.5c.40.16".into())));
        fs::write(root.path().join("0000:01:00.1/class"), "0x030000")?;
        assert_eq!(read(), None);
        Ok(())
    }

    #[test]
    fn filters_unrelated_thermal_zones_and_rejects_ambiguous_discrete_adapters()
    -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        for (i, name, label, milli) in [
            (0, "coretemp", "Package id 0", 61700),
            (1, "coretemp", "Core 0", 90100),
            (2, "nvidia", "", 54000),
            (3, "acpitz", "", 42000),
        ] {
            let p = root.path().join(i.to_string());
            fs::create_dir(&p)?;
            fs::write(p.join("name"), name)?;
            fs::write(p.join("temp1_label"), label)?;
            fs::write(p.join("temp1_input"), milli.to_string())?;
        }
        assert_eq!(
            sample(Sensor::Both, root.path()),
            Temperatures {
                cpu: Some(617),
                gpu: Some(540)
            }
        );
        fs::write(root.path().join("3/name"), "nouveau")?;
        assert_eq!(sample(Sensor::Gpu, root.path()), Temperatures::default());
        Ok(())
    }
}
