//! Display brightness on a Blade is an OS action. Only use the local WMI
//! provider for the one active built-in panel, never external DDC displays.
use super::{choose_path, target_name};
use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Foundation::E_ACCESSDENIED,
        System::{
            Com::*,
            Rpc::{RPC_C_AUTHN_DEFAULT, RPC_C_AUTHZ_DEFAULT},
            Variant::{VARIANT, VT_I4, VT_UI1, VT_UI4},
            Wmi::*,
        },
    },
    core::{BSTR, Error, HRESULT, PCWSTR, w},
};

const DENIED: &str =
    "Windows denied access to display brightness. Use the brightness slider in Windows Settings.";

fn display_error(error: anyhow::Error) -> anyhow::Error {
    if error
        .downcast_ref::<Error>()
        .is_some_and(|e| e.code().0 == WBEM_E_ACCESS_DENIED.0 || e.code() == E_ACCESSDENIED)
    {
        error.context(DENIED)
    } else {
        error
    }
}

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

fn one(service: &IWbemServices, query: &str, id: &str) -> Result<(IWbemClassObject, String)> {
    // SAFETY: result rows are owned COM interfaces on the calling worker.
    unsafe {
        let rows = service.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query),
            WBEM_FLAG_RETURN_IMMEDIATELY | WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_ENSURE_LOCATABLE,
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
                found = Some((row, instance));
            }
        }
    }
    anyhow::bail!("Select one matching display without mirroring")
}

fn read(service: &IWbemServices, id: &str, instance: &str) -> Result<u8> {
    let (row, current) = one(
        service,
        "SELECT * FROM WmiMonitorBrightness WHERE Active = TRUE",
        id,
    )?;
    ensure!(
        current.eq_ignore_ascii_case(instance),
        "The monitor connection changed."
    );
    level(&get(&row, w!("CurrentBrightness"))?)
}

fn level(value: &VARIANT) -> Result<u8> {
    // Variant conversion alone can turn an empty reading into zero.
    ensure!(value.vt() == VT_UI1, "Display brightness unavailable.");
    let level = u32::try_from(value)?;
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
        result.map_err(display_error)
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
        // WMI needs to act as the calling user, including for local
        // queries. Set only this connection's proxy, leaving the process
        // defaults and Windows permissions alone. See Microsoft Learn,
        // "Setting the Security on IWbemServices and Other Proxies".
        CoSetProxyBlanket(
            &service,
            RPC_C_AUTHN_DEFAULT as u32,
            RPC_C_AUTHZ_DEFAULT,
            COLE_DEFAULT_PRINCIPAL,
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        let (method, instance) = one(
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
        change(
            up,
            || read(&service, id, &instance),
            |target| {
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
                method_result(&result)
            },
        )
    }
}

fn method_result(result: &VARIANT) -> Result<()> {
    // WMI can carry a CIM uint32 in a signed VT_I4. Keep the HRESULT
    // bits when a provider reports the denial through ReturnValue.
    let code = match result.vt() {
        VT_I4 => i32::try_from(result)?,
        VT_UI4 => u32::try_from(result)? as i32,
        _ => anyhow::bail!("Display brightness unavailable."),
    };
    HRESULT(code).ok()?;
    ensure!(code == 0, "Display brightness unavailable.");
    Ok(())
}

fn change(
    up: bool,
    mut read: impl FnMut() -> Result<u8>,
    write: impl FnOnce(u8) -> Result<()>,
) -> Result<()> {
    let before = read()?;
    let target = if up {
        before.saturating_add(10).min(100)
    } else {
        before.saturating_sub(10)
    };
    if before == target {
        return Ok(());
    }
    ensure!(read()? == before, "Display brightness unavailable.");
    write(target)?;
    // Panels can round requests to the nearest supported step.
    for ms in [35, 130, 275] {
        if !crate::TEST_SUPPORT {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        let after = read()?;
        if after != before {
            ensure!((after > before) == up, "Display brightness unavailable.");
            return Ok(());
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

#[test]
fn access_denials_stop_the_shortcut_and_identify_the_display() {
    for code in [WBEM_E_ACCESS_DENIED.0, E_ACCESSDENIED.0] {
        let denied = || Error::from_hresult(HRESULT(code));
        let result = change(true, || Err(denied().into()), |_| unreachable!());
        assert_eq!(display_error(result.unwrap_err()).to_string(), DENIED);
        for value in [VARIANT::from(code), VARIANT::from(code as u32)] {
            let error = method_result(&value).unwrap_err();
            let error = display_error(error);
            assert_eq!(error.to_string(), DENIED);
            assert_eq!(error.downcast_ref::<Error>().unwrap().code().0, code);
        }
    }
    assert!(method_result(&VARIANT::from(0i32)).is_ok());
    assert!(method_result(&VARIANT::from(1i32)).is_err());
    assert!(method_result(&VARIANT::default()).is_err());
    assert_ne!(
        display_error(Error::from_hresult(HRESULT(WBEM_E_NOT_FOUND.0)).into()).to_string(),
        DENIED
    );
}

#[test]
fn an_unavailable_brightness_read_cannot_be_mistaken_for_zero() {
    assert_eq!(level(&VARIANT::from(0u8)).unwrap(), 0);
    assert_eq!(level(&VARIANT::from(100u8)).unwrap(), 100);
    for value in [VARIANT::default(), VARIANT::from(101u8), VARIANT::from("0")] {
        assert!(change(true, || level(&value), |_| unreachable!()).is_err());
    }
}

#[test]
fn screen_keys_recheck_the_level_and_only_retry_readback() {
    for (up, levels, target, success) in [
        (true, &[100][..], None, true),
        (false, &[0], None, true),
        (true, &[30, 40], None, false),
        (true, &[95, 95, 95, 100], Some(100), true),
        (false, &[5, 5, 0], Some(0), true),
        (false, &[55, 55, 50], Some(45), true),
        (true, &[30, 30, 20], Some(40), false),
        (true, &[30, 30, 30, 30, 30], Some(40), false),
    ] {
        let mut levels = levels.iter().copied();
        let mut sent = None;
        let result = change(
            up,
            || Ok(levels.next().unwrap()),
            |n| {
                sent = Some(n);
                Ok(())
            },
        );
        assert_eq!(result.is_ok(), success);
        assert_eq!(sent, target);
        assert_eq!(levels.next(), None);
    }
}
