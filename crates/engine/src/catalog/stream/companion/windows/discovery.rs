//! Resolve a single local endpoint owned by an installed companion.
//! Never probe ports, inspect command lines or fall back to a supplied URL.
use super::{Endpoint, Problem, Result};
use std::{
    ffi::OsString,
    mem::offset_of,
    net::Ipv4Addr,
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_FILES, ERROR_SUCCESS, FILETIME,
            GetLastError, INVALID_HANDLE_VALUE, STILL_ACTIVE,
        },
        NetworkManagement::IpHelper::*,
        Networking::WinSock::AF_INET,
        Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
        System::{
            Com::CoTaskMemFree, Diagnostics::ToolHelp::*, RemoteDesktop::ProcessIdToSessionId,
            Threading::*,
        },
        UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, SHGetKnownFolderPath},
    },
    core::GUID,
};

fn folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the shell supplies a terminated string and allocates with
    // CoTaskMemAlloc. Copy it before releasing it on all paths.
    unsafe {
        let mut raw = null_mut();
        if SHGetKnownFolderPath(id, 0, null_mut(), &mut raw) < 0 || raw.is_null() {
            CoTaskMemFree(raw.cast());
            return None;
        }
        let mut n = 0;
        while *raw.add(n) != 0 {
            n += 1;
        }
        let path = OsString::from_wide(std::slice::from_raw_parts(raw, n));
        CoTaskMemFree(raw.cast());
        Some(path.into())
    }
}

fn installed(base: &Path, relative: &str) -> Option<PathBuf> {
    let mut current = base.to_owned();
    for part in Path::new(relative).components() {
        current.push(part);
        let info = current.symlink_metadata().ok()?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
    }
    current.is_file().then_some(current)
}

fn paths() -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if let Some(dir) = folder(&FOLDERID_ProgramFiles) {
        paths.extend(installed(
            &dir,
            r"Logi\LogiPluginService\LogiPluginService.exe",
        ));
    }
    if let Some(dir) = folder(&FOLDERID_ProgramFilesX86) {
        paths.extend(installed(&dir, r"Loupedeck\Loupedeck2\Loupedeck2.exe"));
        if paths.is_empty()
            && installed(&dir, r"Loupedeck\Loupedeck2\configui2\Loupedeck.exe").is_some()
        {
            return Err(Problem::NotRunning);
        }
    }
    if paths.is_empty() {
        return Err(Problem::Missing);
    }
    Ok(paths)
}

fn matching_pids(paths: &[PathBuf]) -> Result<Vec<u32>> {
    // SAFETY: the snapshot uses SDK-sized process records. Read only
    // names, then verify the image path for matching service names.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(Problem::Service);
        }
        let mut matches = Vec::new();
        let mut record = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut record);
        while ok != 0 {
            let end = record
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(record.szExeFile.len());
            if let Ok(name) = String::from_utf16(&record.szExeFile[..end])
                && paths
                    .iter()
                    .filter_map(|p| p.file_name()?.to_str())
                    .any(|s| s.eq_ignore_ascii_case(&name))
            {
                matches.push(record.th32ProcessID);
            }
            ok = Process32NextW(snapshot, &mut record);
        }
        let error = GetLastError();
        CloseHandle(snapshot);
        if error != ERROR_NO_MORE_FILES {
            return Err(Problem::Service);
        }
        Ok(matches)
    }
}

fn creation_time(id: u32, paths: &[PathBuf]) -> Option<u64> {
    // SAFETY: this limited-query handle stays open through image and
    // session verification. No code or memory is read from the process.
    unsafe {
        let mut ours = 0;
        let mut theirs = 0;
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut ours) == 0
            || ProcessIdToSessionId(id, &mut theirs) == 0
            || ours != theirs
        {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return None;
        }
        let [mut born, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        let mut status = 0;
        let valid = crate::programs::process_path(id)
            .is_some_and(|image| paths.iter().any(|p| crate::programs::same_path(p, &image)))
            && GetProcessTimes(process, &mut born, &mut exit, &mut kernel, &mut user) != 0
            && GetExitCodeProcess(process, &mut status) != 0
            && status == STILL_ACTIVE as u32;
        CloseHandle(process);
        valid.then_some(u64::from(born.dwHighDateTime) << 32 | u64::from(born.dwLowDateTime))
    }
}

// GetExtendedTcpTable writes a count followed by DWORD-aligned records.
// Keep the native table local. Retain only rows matching both the expected
// owner and the IPv4 loopback address.
fn table(
    class: TCP_TABLE_CLASS,
    mut accepts: impl FnMut(&MIB_TCPROW_OWNER_PID) -> bool,
) -> Result<Vec<MIB_TCPROW_OWNER_PID>> {
    const OFFSET: usize = offset_of!(MIB_TCPTABLE_OWNER_PID, table);
    const ROW: usize = size_of::<MIB_TCPROW_OWNER_PID>();
    let mut bytes = 4096u32;
    for _ in 0..3 {
        if !(4..=4 * 1024 * 1024).contains(&bytes) {
            return Err(Problem::Service);
        }
        let mut buf = vec![0u32; (bytes as usize).div_ceil(4)];
        // SAFETY: the buffer holds at least the supplied byte count,
        // aligned to a DWORD. The result count is checked before access.
        let error = unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut bytes,
                0,
                AF_INET.into(),
                class,
                0,
            )
        };
        if error == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        let count = buf[0] as usize;
        if error != ERROR_SUCCESS || count > (buf.len() * 4 - OFFSET) / ROW {
            return Err(Problem::Service);
        }
        // SAFETY: MIB_TCPROW_OWNER_PID consists exclusively of u32 fields.
        // The table offset and stride use the same SDK layout as the call.
        let rows = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr().byte_add(OFFSET).cast::<MIB_TCPROW_OWNER_PID>(),
                count,
            )
        };
        return Ok(rows
            .iter()
            .copied()
            .filter(|row| {
                row.dwLocalAddr.to_ne_bytes() == Ipv4Addr::LOCALHOST.octets() && accepts(row)
            })
            .collect());
    }
    Err(Problem::Service)
}

fn port(network: u32) -> u16 {
    u16::from_be(network as u16)
}

pub(super) fn discover() -> Result<Endpoint> {
    let paths = paths()?;
    let owners: Vec<_> = matching_pids(&paths)?
        .into_iter()
        .filter_map(|id| Some((id, creation_time(id, &paths)?)))
        .collect();
    if owners.is_empty() {
        return Err(Problem::NotRunning);
    }
    let rows = table(TCP_TABLE_OWNER_PID_LISTENER, |row| {
        row.dwState == MIB_TCP_STATE_LISTEN as u32
            && owners.iter().any(|&(id, _)| id == row.dwOwningPid)
            && port(row.dwLocalPort) != 0
    })?;
    let [row] = rows.as_slice() else {
        return Err(Problem::Service);
    };
    let process = row.dwOwningPid;
    let started = owners
        .iter()
        .find(|&&(id, _)| id == process)
        .ok_or(Problem::Service)?
        .1;
    Ok(Endpoint {
        process,
        started,
        port: port(row.dwLocalPort),
    })
}

fn peer(row: &MIB_TCPROW_OWNER_PID, expected: Endpoint, local: u16) -> bool {
    row.dwState == MIB_TCP_STATE_ESTAB as u32
        && row.dwOwningPid == expected.process
        && port(row.dwLocalPort) == expected.port
        && row.dwRemoteAddr.to_ne_bytes() == Ipv4Addr::LOCALHOST.octets()
        && port(row.dwRemotePort) == local
}

pub(super) fn verify(expected: Endpoint, local: u16) -> Result<()> {
    if discover()? != expected
        || table(TCP_TABLE_OWNER_PID_CONNECTIONS, |row| {
            peer(row, expected, local)
        })?
        .len()
            != 1
    {
        return Err(Problem::Service);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn connection_must_belong_to_the_verified_server_and_client_tuple() {
    let owner = Endpoint {
        process: 22,
        port: 39172,
        started: 9,
    };
    let row = MIB_TCPROW_OWNER_PID {
        dwState: MIB_TCP_STATE_ESTAB as u32,
        dwOwningPid: owner.process,
        dwLocalPort: owner.port.to_be().into(),
        dwRemoteAddr: u32::from_ne_bytes([127, 0, 0, 1]),
        dwRemotePort: 18003u16.to_be().into(),
        ..Default::default()
    };
    assert!(peer(&row, owner, 18003));
    assert!(!peer(&row, owner, 18002));
    assert!(!peer(
        &row,
        Endpoint {
            process: 23,
            ..owner
        },
        18003
    ));
    assert!(!peer(
        &row,
        Endpoint {
            port: 39171,
            ..owner
        },
        18003
    ));
    assert!(!peer(
        &MIB_TCPROW_OWNER_PID {
            dwRemoteAddr: 0,
            ..row
        },
        owner,
        18003
    ));
}
