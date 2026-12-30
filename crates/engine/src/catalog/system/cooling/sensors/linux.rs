use super::{Figures, Probe, Provider, Sample, Sensor, Temperatures, deci};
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

fn text(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

pub(super) fn sample(sensor: Sensor, root: &Path) -> Temperatures {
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
        let hottest = hottest(&path, &name);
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

fn hottest(path: &Path, name: &str) -> Option<u16> {
    let mut hottest = None;
    for item in fs::read_dir(path).into_iter().flatten().flatten().take(512) {
        let n = item.file_name();
        let Some(n) = n.to_str() else { continue };
        let Some(ch) = n.strip_suffix("_input").filter(|n| n.starts_with("temp")) else {
            continue;
        };
        let label = text(&path.join(format!("{ch}_label"))).unwrap_or_default();
        let valid = match name {
            "coretemp" => label.starts_with("Package id "),
            "k10temp" => matches!(label.as_str(), "Tctl" | "Tdie"),
            _ => ch == "temp1" && matches!(label.as_str(), "" | "GPU" | "GPU Core" | "GPU core"),
        };
        if valid
            && let Some(n) = text(&item.path())
                .and_then(|s| s.parse::<i32>().ok())
                .and_then(|n| deci(f64::from(n) / 1000.))
        {
            hottest = Some(hottest.map_or(n, |prev: u16| prev.max(n)));
        }
    }
    hottest
}

fn amdgpu(path: &Path) -> Option<Figures> {
    // One hwmon node owns both the display temperature and the optional
    // SoC counters. An APU's power can include the CPU. These measurements
    // are never candidates for a reviewed external GPU fan curve.
    let number = |field: &str| text(&path.join(field))?.parse::<u64>().ok();
    if !matches!(
        text(&path.join("temp1_label")).as_deref(),
        None | Some("edge" | "GPU")
    ) {
        return None;
    }
    let clock = |field| {
        let mhz = number(field)? / 1_000_000;
        (1..=100_000).contains(&mhz).then_some(mhz as u32)
    };
    Some(Figures {
        temperature: deci(number("temp1_input")? as f64 / 1000.)?,
        load: number("device/gpu_busy_percent")
            .filter(|&v| v <= 100)
            .map(|v| (v * 10) as u16),
        graphics_mhz: clock("freq1_input"),
        memory_mhz: clock("freq2_input"),
        milliwatts: number("power1_input")
            .filter(|v| (1000..=2_000_000_000).contains(v))
            .map(|v| (v / 1000) as u32),
        ..Default::default()
    })
}

fn measure(path: &Path, name: &str, provider: Provider) -> Option<Probe> {
    use std::os::unix::fs::MetadataExt;
    let key = path.metadata().ok()?.ino();
    let figures = if provider == Provider::Amdgpu {
        amdgpu(path)?
    } else {
        Figures {
            temperature: hottest(path, name)?,
            ..Default::default()
        }
    };
    (path.metadata().ok()?.ino() == key && text(&path.join("name"))? == name).then_some(Probe {
        provider,
        key,
        figures,
    })
}

pub(super) fn display(root: &Path) -> Sample {
    let mut sample = Sample::default();
    let mut nvidia = Vec::new();
    let mut amd = Vec::new();
    for entry in fs::read_dir(root).into_iter().flatten().flatten().take(128) {
        let path = entry.path();
        let Some(name) = text(&path.join("name")) else {
            continue;
        };
        let provider = match name.as_str() {
            "coretemp" => Provider::Coretemp,
            "k10temp" => Provider::K10temp,
            "nvidia" => Provider::Nvidia,
            "nouveau" => Provider::Nouveau,
            "amdgpu" => {
                amd.push(path);
                continue;
            }
            _ => continue,
        };
        if matches!(provider, Provider::Nvidia | Provider::Nouveau) {
            nvidia.push((path, name, provider));
        } else if let Some(cpu) = measure(&path, &name, provider)
            && sample
                .cpu
                .is_none_or(|old| old.figures.temperature < cpu.figures.temperature)
        {
            sample.cpu = Some(cpu);
        }
    }
    // Mirror the single NVIDIA selection used for curves. Only if there
    // is no such provider can an unambiguous AMD display sample be shown.
    sample.gpu = match (&nvidia[..], &amd[..]) {
        ([(path, name, provider)], _) => measure(path, name, *provider),
        ([], [path]) => measure(path, "amdgpu", Provider::Amdgpu),
        _ => None,
    };
    sample
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_hwmon_owns_each_readout_and_display_only_metrics_cannot_drive_a_fan()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for (i, name, label, milli) in [
            (0, "coretemp", "Package id 0", 61700),
            (1, "k10temp", "Tdie", 67000),
            (2, "amdgpu", "edge", 54000),
        ] {
            let p = root.join(format!("hwmon{i}"));
            fs::create_dir_all(p.join("device"))?;
            fs::write(p.join("name"), name)?;
            fs::write(p.join("temp1_label"), label)?;
            fs::write(p.join("temp1_input"), milli.to_string())?;
            fs::write(p.join("freq1_input"), "2000000000")?;
            fs::write(p.join("freq2_input"), "1750000000")?;
            fs::write(p.join("power1_input"), "104900000")?;
            fs::write(p.join("device/gpu_busy_percent"), "78")?;
        }
        let snap = display(root);
        let cpu = snap.cpu.unwrap();
        assert_eq!(cpu.provider, Provider::K10temp);
        assert_eq!(
            cpu.figures,
            Figures {
                temperature: 670,
                ..Default::default()
            }
        );
        let gpu = snap.gpu.unwrap();
        assert_eq!(gpu.provider, Provider::Amdgpu);
        assert_eq!(
            gpu.figures,
            Figures {
                temperature: 540,
                load: Some(780),
                graphics_mhz: Some(2000),
                memory_mhz: Some(1750),
                milliwatts: Some(104900),
                ..Default::default()
            }
        );
        assert!(sample(Sensor::Gpu, root).gpu.is_none());
        fs::write(root.join("hwmon2/device/gpu_busy_percent"), "101")?;
        fs::write(root.join("hwmon2/freq1_input"), "-1")?;
        fs::write(root.join("hwmon2/power1_input"), "0")?;
        assert_eq!(
            display(root).gpu.unwrap().figures,
            Figures {
                temperature: 540,
                memory_mhz: Some(1750),
                ..Default::default()
            }
        );
        fs::write(root.join("hwmon0/name"), "amdgpu")?;
        assert!(display(root).gpu.is_none());
        fs::write(root.join("hwmon0/name"), "nvidia")?;
        fs::write(root.join("hwmon0/temp1_label"), "GPU")?;
        let nvidia = display(root).gpu.unwrap();
        assert_eq!(nvidia.provider, Provider::Nvidia);
        assert_eq!(
            nvidia.figures,
            Figures {
                temperature: 617,
                ..Default::default()
            }
        );
        fs::write(root.join("hwmon1/name"), "nouveau")?;
        assert!(display(root).gpu.is_none());
        Ok(())
    }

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
