//! Read the discrete adapter through Windows. On an optional CPU curve,
//! use the package sensor from an already running local LibreHardwareMonitor.
//! No drivers, processes, remote WMI namespaces or polling services are installed.
use super::{Figures, Probe, Provider, Sample, Sensor, Temperatures, deci};
mod dashboard;
pub(super) fn display() -> Sample {
    dashboard::read()
}
use windows::{
    Win32::System::{Com::*, Variant::VARIANT, Wmi::*},
    core::{BSTR, w},
};
use windows_sys::Wdk::Graphics::Direct3D::*;

pub(super) fn sample(s: Sensor) -> Temperatures {
    Temperatures {
        cpu: if s.cpu() { package() } else { None },
        gpu: if s.gpu() { discrete() } else { None },
    }
}
fn package() -> Option<u16> {
    wmi(read_package)
}
fn wmi<T>(read: impl FnOnce(&IWbemServices) -> Option<T>) -> Option<T> {
    // SAFETY: This dedicated thread owns the COM apartment. All WMI
    // interfaces and VARIANTs are dropped before releasing that apartment.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let v = service().and_then(|service| read(&service));
        CoUninitialize();
        v
    }
}
fn service() -> Option<IWbemServices> {
    // SAFETY: only the local provider is queried. Return pointers refer to
    // initialized owned objects and a one-element result buffer per call.
    unsafe {
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let empty = BSTR::new();
        locator
            .ConnectServer(
                &BSTR::from(r"ROOT\LibreHardwareMonitor"),
                &empty,
                &empty,
                &empty,
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &empty,
                None,
            )
            .ok()
    }
}

fn read_package(service: &IWbemServices) -> Option<u16> {
    // SAFETY: The service and request strings are owned for the full query.
    // Each Next call gets one output slot, released before the next call.
    unsafe {
        let query = BSTR::from(
            "SELECT Value FROM Sensor WHERE SensorType='Temperature' AND (Name='CPU Package' OR Name='Core (Tdie)' OR Name='Core (Tctl/Tdie)')",
        );
        let rows = service
            .ExecQuery(
                &BSTR::from("WQL"),
                &query,
                WBEM_FLAG_RETURN_IMMEDIATELY | WBEM_FLAG_FORWARD_ONLY,
                None,
            )
            .ok()?;
        let mut result = None;
        for _ in 0..4 {
            let mut v = [None];
            let mut count = 0;
            let status = rows.Next(200, &mut v, &mut count);
            if status.is_err() || status.0 == WBEM_S_TIMEDOUT.0 {
                return None;
            }
            if count == 0 {
                return result;
            }
            let row = v[0].take()?;
            let mut value = VARIANT::default();
            row.Get(w!("Value"), 0, &mut value, None, None).ok()?;
            let t = deci(f64::try_from(&value).ok()?)?;
            result = Some(result.map_or(t, |x: u16| x.max(t)));
        }
        None
    }
}
fn discrete() -> Option<u16> {
    adapter(true)?.1
}
pub(super) fn adapter(temperature: bool) -> Option<(u32, Option<u16>)> {
    single_nvidia(|handle, id, _| {
        let value = if temperature {
            query::<D3DKMT_ADAPTER_PERFDATA>(handle, KMTQAITYPE_ADAPTERPERFDATA)
                .and_then(|p| deci(f64::from(p.Temperature) / 10.))
        } else {
            None
        };
        (id, value)
    })
}

pub(super) fn video_bios() -> Option<(u32, String)> {
    single_nvidia(|handle, id, _| {
        // Device IDs and BIOS must refer to the same physical GPU. Do
        // not pick adapter zero in a linked set or use the driver version.
        let count =
            query::<D3DKMT_PHYSICAL_ADAPTER_COUNT>(handle, KMTQAITYPE_PHYSICALADAPTERCOUNT)?;
        if count.Count != 1 {
            return None;
        }
        let gpu = query::<D3DKMT_GPUVERSION>(handle, KMTQUITYPE_GPUVERSION)?;
        let n = gpu.BiosVersion.iter().position(|c| *c == 0)?;
        Some((id, String::from_utf16(&gpu.BiosVersion[..n]).ok()?))
    })?
}

fn single_nvidia<T>(mut sample: impl FnMut(u32, u32, u64) -> T) -> Option<T> {
    let mut adapters = D3DKMT_ENUMADAPTERS::default();
    // SAFETY: enumeration uses the SDK's fixed-size structure. All returned
    // handles are closed exactly once, including unselected adapters.
    if unsafe { D3DKMTEnumAdapters(&mut adapters) } < 0 {
        return None;
    }
    let mut readings = Vec::new();
    for info in adapters.Adapters.iter().take(adapters.NumAdapters as usize) {
        if info.hAdapter == 0 {
            continue;
        }
        if let Some(ids) =
            query::<D3DKMT_QUERY_DEVICE_IDS>(info.hAdapter, KMTQAITYPE_PHYSICALADAPTERDEVICEIDS)
            && ids.DeviceIds.VendorID == 0x10de
        {
            let key =
                (info.AdapterLuid.HighPart as u64) << 32 | u64::from(info.AdapterLuid.LowPart);
            readings.push(sample(info.hAdapter, ids.DeviceIds.DeviceID, key));
        }
        // SAFETY: each adapter is an open enumeration handle.
        unsafe {
            D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
                hAdapter: info.hAdapter,
            });
        }
    }
    (readings.len() == 1).then(|| readings.pop()).flatten()
}
fn query<T: Default>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE) -> Option<T> {
    let mut value = T::default();
    let mut req = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: std::ptr::from_mut(&mut value).cast(),
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    // SAFETY: private to this module, called with the matching C adapter
    // record type and byte count. Input and output live through the call.
    (unsafe { D3DKMTQueryAdapterInfo(&mut req) } >= 0).then_some(value)
}
