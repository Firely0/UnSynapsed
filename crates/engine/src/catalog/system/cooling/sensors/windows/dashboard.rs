//! Auxiliary metrics for the visible chart. Sensor IDs are matched within
//! one local WMI response or one unambiguous display adapter sample.
use super::*;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use windows::core::PCWSTR;

pub(super) fn read() -> Sample {
    let cpu = wmi(processors);
    let gpu = single_nvidia(|handle, _, key| {
        let count =
            query::<D3DKMT_PHYSICAL_ADAPTER_COUNT>(handle, KMTQAITYPE_PHYSICALADAPTERCOUNT)?;
        if count.Count != 1 {
            return None;
        }
        gpu_sample(key, query(handle, KMTQAITYPE_ADAPTERPERFDATA)?)
    })
    .flatten();
    Sample { cpu, gpu }
}

fn gpu_sample(key: u64, data: D3DKMT_ADAPTER_PERFDATA) -> Option<Probe> {
    if data.PhysicalAdapterIndex != 0 {
        return None;
    }
    // D3DKMT_ADAPTER_PERFDATA reports memory Hz and relative power in
    // tenths of one percent. Neither a core frequency nor a watt reading.
    let clock = data.MemoryFrequency / 1_000_000;
    Some(Probe {
        provider: Provider::WindowsAdapter,
        key,
        figures: Figures {
            temperature: deci(f64::from(data.Temperature) / 10.)?,
            power_percent: (1..=3000)
                .contains(&data.Power)
                .then_some(data.Power as u16),
            memory_mhz: (1..=100_000).contains(&clock).then_some(clock as u32),
            ..Default::default()
        },
    })
}

fn processors(service: &IWbemServices) -> Option<Probe> {
    let query = BSTR::from(concat!(
        "SELECT Name, SensorType, Parent, Identifier, Value FROM Sensor WHERE ",
        "(SensorType='Temperature' AND (Name='CPU Package' OR Name='Core (Tdie)' OR Name='Core (Tctl/Tdie)')) OR ",
        "(SensorType='Power' AND (Name='CPU Package' OR Name='Package')) OR ",
        "(SensorType='Load' AND Name='CPU Total') OR ",
        "(SensorType='Clock' AND (Name LIKE 'CPU Core%' OR Name LIKE 'Core #%'))"
    ));
    // SAFETY: Only the local LibreHardwareMonitor service is accepted. Each
    // Next writes to one owned object slot. Drop each object and its values
    // inside the same worker apartment. Never retain raw device paths.
    let rows = unsafe {
        service.ExecQuery(
            &BSTR::from("WQL"),
            &query,
            WBEM_FLAG_RETURN_IMMEDIATELY | WBEM_FLAG_FORWARD_ONLY,
            None,
        )
    }
    .ok()?;
    let start = Instant::now();
    let mut packages = Packages::default();
    for _ in 0..192 {
        if start.elapsed() >= Duration::from_millis(750) {
            return None;
        }
        let mut object = [None];
        let mut count = 0;
        // SAFETY: Next receives a one-element result buffer and count.
        let status = unsafe { rows.Next(125, &mut object, &mut count) };
        if status.is_err() || status.0 == WBEM_S_TIMEDOUT.0 {
            return None;
        }
        if count == 0 {
            return packages.hottest();
        }
        if let Some(row) = object[0].take() {
            packages.insert_row(&row);
        }
    }
    None
}

#[derive(Default)]
struct Packages(BTreeMap<u64, Figures>);

impl Packages {
    fn insert_row(&mut self, row: &IWbemClassObject) -> Option<()> {
        let field = |name: PCWSTR| {
            let mut v = VARIANT::default();
            // SAFETY: Static, terminated field names and an owned result.
            unsafe { row.Get(name, 0, &mut v, None, None) }.ok()?;
            Some(v)
        };
        let text = |name| {
            let value = BSTR::try_from(&field(name)?).ok()?;
            String::from_utf16(&value).ok().filter(|s| s.len() <= 100)
        };
        self.insert(
            &text(w!("Parent"))?,
            &text(w!("Identifier"))?,
            &text(w!("SensorType"))?,
            &text(w!("Name"))?,
            f64::try_from(&field(w!("Value"))?).ok()?,
        );
        Some(())
    }

    fn insert(&mut self, parent: &str, identifier: &str, kind: &str, name: &str, value: f64) {
        // Sensor.Value in the WMI provider defaults to zero when a reading
        // is missing. Never show it as a measured idle load or clock.
        if !value.is_finite() || value <= 0. {
            return;
        }
        let Some((family, index)) = parent.strip_prefix('/').and_then(|p| p.split_once('/')) else {
            return;
        };
        let (Some(index), "intelcpu" | "amdcpu") = (number(index), family) else {
            return;
        };
        let Some((ty, id)) = identifier
            .strip_prefix(parent)
            .and_then(|s| s.strip_prefix('/'))
            .and_then(|s| s.split_once('/'))
        else {
            return;
        };
        if !ty.eq_ignore_ascii_case(kind) || number(id).is_none() {
            return;
        }
        let key = (u64::from(family == "amdcpu") << 16) | u64::from(index);
        let figures = self.0.entry(key).or_default();
        match (kind, name) {
            ("Temperature", "CPU Package" | "Core (Tdie)" | "Core (Tctl/Tdie)") => {
                if let Some(v) = deci(value) {
                    figures.temperature = figures.temperature.max(v);
                }
            }
            ("Power", "CPU Package" | "Package") if (0.001..=2000.).contains(&value) => {
                figures.milliwatts = Some((value * 1000.).round() as u32);
            }
            ("Load", "CPU Total") if value <= 100. => {
                figures.load = Some((value * 10.).round() as u16);
            }
            ("Clock", _) if (1.0..=20_000.).contains(&value) && core_clock(name) => {
                figures.highest_core_mhz = figures.highest_core_mhz.max(Some(value.round() as u32));
            }
            _ => {}
        }
    }

    fn hottest(self) -> Option<Probe> {
        let (key, figures) = self
            .0
            .into_iter()
            .filter(|(_, f)| f.temperature > 0)
            .max_by_key(|(_, f)| f.temperature)?;
        Some(Probe {
            provider: Provider::LibreHardwareMonitor,
            key,
            figures,
        })
    }
}

fn number(s: &str) -> Option<u16> {
    let n = s.parse::<u16>().ok()?;
    (s == n.to_string()).then_some(n)
}

fn core_clock(name: &str) -> bool {
    let core = name.strip_prefix("CPU ").unwrap_or(name);
    core == "Core"
        || core
            .strip_prefix("Core #")
            .is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_clock_and_power_follow_only_the_selected_package() {
        let mut p = Packages::default();
        for (parent, kind, name, n) in [
            ("/intelcpu/0", "Temperature", "CPU Package", 64.2),
            ("/intelcpu/0", "Load", "CPU Total", 73.1),
            ("/intelcpu/0", "Power", "CPU Package", 125.),
            ("/intelcpu/0", "Clock", "CPU Core #1", 5500.),
            ("/amdcpu/0", "Temperature", "Core (Tdie)", 71.2),
            ("/amdcpu/0", "Load", "CPU Total", 37.2),
            ("/amdcpu/0", "Clock", "Core #1", 3200.),
            ("/amdcpu/0", "Clock", "Core #2", 2700.),
            ("/amdcpu/0", "Power", "Package", 72.5),
            ("/amdcpu/0", "Power", "Core #1 (SMU)", 25.),
            ("/amdcpu/0", "Clock", "Bus Speed", 9800.),
            ("/amdcpu/0", "Clock", "Core #1 Effective", 7200.),
            ("/amdcpu/1", "Load", "CPU Total", 97.),
            ("/amdcpu/1", "Temperature", "GPU Core", 105.),
            ("/amdcpu/+0", "Temperature", "Core (Tdie)", 103.),
            ("/gpu-nvidia/0", "Temperature", "CPU Package", 101.),
            ("/amdcpu/0", "Load", "CPU Total", 0.),
            ("/amdcpu/0", "Load", "CPU Total", 109.),
            ("/amdcpu/0", "Clock", "Core #1", f64::NAN),
            ("/amdcpu/0", "Power", "Package", f64::INFINITY),
        ] {
            p.insert(parent, &format!("{parent}/{kind}/0"), kind, name, n);
        }
        for id in [
            "/amdcpu/1/load/1",
            "/amdcpu/0/power/1",
            "/amdcpu/0/load/1/2",
        ] {
            p.insert("/amdcpu/0", id, "Load", "CPU Total", 99.);
        }
        let probe = p.hottest().unwrap();
        assert_eq!(probe.provider, Provider::LibreHardwareMonitor);
        assert_eq!(
            probe.figures,
            Figures {
                temperature: 712,
                load: Some(372),
                highest_core_mhz: Some(3200),
                milliwatts: Some(72_500),
                ..Default::default()
            }
        );
    }

    #[test]
    fn gpu_reports_memory_clock_and_relative_power_only() {
        let mut data = D3DKMT_ADAPTER_PERFDATA {
            Temperature: 536,
            Power: 851,
            MemoryFrequency: 1_950_000_000,
            ..Default::default()
        };
        let gpu = gpu_sample(4, data).unwrap();
        assert_eq!(gpu.key, 4);
        assert_eq!(
            gpu.figures,
            Figures {
                temperature: 536,
                power_percent: Some(851),
                memory_mhz: Some(1950),
                ..Default::default()
            }
        );
        data.MemoryFrequency = u64::MAX;
        data.Power = u32::MAX;
        assert_eq!(
            gpu_sample(4, data).unwrap().figures,
            Figures {
                temperature: 536,
                ..Default::default()
            }
        );
        data.PhysicalAdapterIndex = 1;
        assert!(gpu_sample(4, data).is_none());
        data.PhysicalAdapterIndex = 0;
        data.Temperature = 0;
        assert!(gpu_sample(4, data).is_none());
    }
}
