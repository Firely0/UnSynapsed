//! Display brightness on a Blade is an OS action. Only use the local WMI
//! provider for the one active built-in panel, never external DDC displays.
use super::{choose_path, target_name};
use anyhow::{Context, Result, ensure};
use windows::{
    Win32::System::{Com::*, Variant::VARIANT, Wmi::*},
    core::{BSTR, PCWSTR, w},
};

fn panel(pid: u16) -> Result<String> {
    let paths = crate::catalog::display::active_paths()?;
    let selected = choose_path(&paths, pid, |_| None)?;
    let path = target_name(selected)?.monitorDevicePath;
    let end = path
        .iter()
        .position(|v| *v == 0)
        .context("Missing display path")?;
    let id = String::from_utf16(&path[..end])?;
    native_id(&id).context("Missing display path")
}

fn native_id(path: &str) -> Option<String> {
    let (id, _class) = path.strip_prefix(r"\\?\")?.rsplit_once("#{")?;
    let id = id.replace('#', r"\").to_ascii_uppercase();
    (id.starts_with(r"DISPLAY\") && id.split('\\').count() == 3).then_some(id)
}

fn same_panel(id: &str, instance: &str) -> bool {
    instance.rsplit_once('_').is_some_and(|(p, n)| {
        p.eq_ignore_ascii_case(id) && !n.is_empty() && n.bytes().all(|v| v.is_ascii_digit())
    })
}

// All names below are compile-time constants from the local WMI provider.
fn get(row: &IWbemClassObject, name: PCWSTR) -> Result<VARIANT> {
    let mut value = VARIANT::default();
    // SAFETY: name points to a static, nul-terminated UTF-16 property.
    unsafe {
        row.Get(name, 0, &mut value, None, None)?;
    }
    Ok(value)
}

fn one(service: &IWbemServices, query: &str, id: &str) -> Result<IWbemClassObject> {
    // SAFETY: result rows are owned COM interfaces on the calling worker.
    unsafe {
        let rows = service.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query),
            WBEM_FLAG_RETURN_IMMEDIATELY | WBEM_FLAG_FORWARD_ONLY,
            None,
        )?;
        let mut found = None;
        for _ in 0..16 {
            let mut result = [None];
            let mut count = 0;
            let status = rows.Next(350, &mut result, &mut count);
            status.ok()?;
            ensure!(
                status.0 != WBEM_S_TIMEDOUT.0,
                "Display brightness unavailable."
            );
            if count == 0 {
                return found.context("The selected display is not active");
            }
            let row = result[0].take().context("Missing display path")?;
            let instance = BSTR::try_from(&get(&row, w!("InstanceName"))?)?.to_string();
            if same_panel(id, &instance) {
                ensure!(
                    found.is_none(),
                    "Select one matching display without mirroring"
                );
                found = Some(row);
            }
        }
    }
    anyhow::bail!("Select one matching display without mirroring")
}

fn read(service: &IWbemServices, id: &str) -> Result<u8> {
    let row = one(
        service,
        "SELECT * FROM WmiMonitorBrightness WHERE Active = TRUE",
        id,
    )?;
    let level = u32::try_from(&get(&row, w!("CurrentBrightness"))?)?;
    ensure!(level <= 100, "Display brightness unavailable.");
    Ok(level as u8)
}

pub(crate) fn step(pid: u16, up: bool) -> Result<()> {
    ensure!(!crate::TEST_SUPPORT, "Display brightness unavailable.");
    let id = panel(pid)?;
    // SAFETY: this action always runs on its own short-lived worker. Its
    // COM references drop before we release the worker's apartment.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = adjust(pid, &id, up);
        CoUninitialize();
        result
    }
}

fn adjust(pid: u16, id: &str, up: bool) -> Result<()> {
    // SAFETY: local, constant class and method, valid COM output slots.
    // WmiSetBrightness takes a uint32 timeout and uint8 percentage.
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let empty = BSTR::new();
        let service = locator.ConnectServer(
            &BSTR::from(r"ROOT\WMI"),
            &empty,
            &empty,
            &empty,
            WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
            &empty,
            None,
        )?;
        let method = one(
            &service,
            "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active = TRUE",
            id,
        )?;
        let path = BSTR::try_from(&get(&method, w!("__RELPATH"))?)?;
        ensure!(
            path.to_string().starts_with("WmiMonitorBrightnessMethods."),
            "Missing display path"
        );
        let mut class = None;
        service.GetObject(
            &BSTR::from("WmiMonitorBrightnessMethods"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&mut class),
            None,
        )?;
        let mut input = None;
        class
            .context("Display brightness unavailable.")?
            .GetMethod(w!("WmiSetBrightness"), 0, &mut input, std::ptr::null_mut())?;
        let args = input
            .context("Display brightness unavailable.")?
            .SpawnInstance(0)?;
        let before = read(&service, id)?;
        let target = if up {
            before.saturating_add(10).min(100)
        } else {
            before.saturating_sub(10)
        };
        if before == target {
            return Ok(());
        }
        args.Put(w!("Timeout"), 0, &VARIANT::from(0i32), 0)?;
        args.Put(w!("Brightness"), 0, &VARIANT::from(target), 0)?;
        ensure!(panel(pid)? == id, "The monitor connection changed.");
        let mut output = None;
        service.ExecMethod(
            &path,
            &BSTR::from("WmiSetBrightness"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            &args,
            Some(&mut output),
            None,
        )?;
        let result = get(
            &output.context("Display brightness unavailable.")?,
            w!("ReturnValue"),
        )?;
        ensure!(
            u32::try_from(&result)? == 0,
            "Display brightness unavailable."
        );
        // Panels can round requests to the nearest supported step.
        for ms in [35, 130, 275] {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            let after = read(&service, id)?;
            if after != before {
                ensure!((after > before) == up, "Display brightness unavailable.");
                return Ok(());
            }
        }
    }
    anyhow::bail!("Display brightness unavailable.")
}

#[test]
fn only_the_embedded_panel_with_an_exact_instance_suffix_matches() {
    let id = native_id(r"\\?\DISPLAY#SAMPLE#1&port&2#{0000}").unwrap();
    assert!(same_panel(&id, r"DISPLAY\sample\1&port&2_0"));
    assert!(!same_panel(&id, r"DISPLAY\sample\1&port&20_0"));
    assert!(!same_panel(&id, r"DISPLAY\sample\1&port&2_"));
    assert!(!same_panel(&id, r"DISPLAY\sample\1&port&2_0x"));
}
