//! Display a possible macOS permission owner, never an authorization.
//! Prefer the running bundle. A standalone binary can inherit a terminal
//! or launcher as its responsible app. Read no titles or command lines.

fn bundle(path: &str) -> Option<&str> {
    if !path.starts_with('/')
        || path.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || path[1..].split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return None;
    }
    let (base, binary) = path.rsplit_once("/Contents/MacOS/")?;
    let name = base.rsplit('/').next()?;
    (!binary.contains('/') && name.len() > 4 && name.ends_with(".app")).then_some(base)
}

fn identify(exe: &str, mut parent: impl FnMut() -> Option<String>) -> Option<String> {
    if let Some(own) = bundle(exe) {
        return Some(own.to_owned());
    }
    for _ in 0..8 {
        let path = parent()?;
        if let Some(app) = bundle(&path) {
            return Some(app.to_owned());
        }
    }
    None
}

#[cfg(target_os = "macos")]
pub(super) fn current() -> Option<&'static str> {
    static HOST: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        if unsynapsed_engine::TEST_SUPPORT {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        let mut pid = std::process::id();
        identify(exe.to_str()?, || {
            pid = info(pid)?.pbi_ppid;
            let before = info(pid)?;
            let binary = crate::programs::process_path(i32::try_from(pid).ok()?)?;
            let after = info(pid)?;
            // A recycled process ID is not evidence of a launch host.
            if (
                before.pbi_start_tvsec,
                before.pbi_start_tvusec,
                before.pbi_ppid,
            ) != (
                after.pbi_start_tvsec,
                after.pbi_start_tvusec,
                after.pbi_ppid,
            ) {
                return None;
            }
            binary.into_os_string().into_string().ok()
        })
    })
    .as_deref()
}

#[cfg(target_os = "macos")]
fn info(pid: u32) -> Option<libc::proc_bsdinfo> {
    if pid <= 1 {
        return None;
    }
    let mut record = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: PROC_PIDTBSDINFO writes one proc_bsdinfo to the supplied
    // buffer. Require the full record before reading it. geteuid takes no
    // arguments. Limit lookup to ancestors under the current user.
    unsafe {
        if libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            record.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return None;
        }
        let value = record.assume_init();
        (value.pbi_pid == pid && value.pbi_uid == libc::geteuid()).then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_app_and_terminal_launch_are_labeled_without_guessing_from_the_filename() {
        let app = "/Applications/My App.app/Contents/MacOS/UnSynapsed";
        assert_eq!(
            identify(app, || panic!("no parent lookup")).as_deref(),
            Some("/Applications/My App.app")
        );
        let mut parents = [
            "/bin/zsh",
            "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
        ]
        .into_iter();
        assert_eq!(
            identify("/opt/UnSynapsed", || parents.next().map(str::to_owned)).as_deref(),
            Some("/System/Applications/Utilities/Terminal.app")
        );
        assert_eq!(identify("/opt/UnSynapsed", || None), None);
        let mut count = 0;
        assert!(
            identify("/opt/UnSynapsed", || {
                count += 1;
                Some("/bin/sh".into())
            })
            .is_none()
        );
        assert_eq!(count, 8);
    }

    #[test]
    fn misleading_or_incomplete_launch_paths_do_not_name_a_permission_owner() {
        for path in [
            "Terminal.app/Contents/MacOS/Terminal",
            "/Applications/Example.app/Contents/Resources/UnSynapsed",
            "/Applications/Unsafe\nApp.app/Contents/MacOS/X",
            "/Applications/Fake\u{202e}.app/Contents/MacOS/X",
            "/Applications/Example.app/Contents/MacOS/../../bin",
            "/Applications/Example.app/Contents/MacOS/",
            "/Applications/.app/Contents/MacOS/app",
        ] {
            assert!(bundle(path).is_none(), "{path:?}");
        }
    }
}
