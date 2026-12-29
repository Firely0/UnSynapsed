//! Resolve the local Pulse cookie only after connecting to our user's
//! socket. The client's default lookup ignores XDG_CONFIG_HOME.
use std::{
    env, fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(super) fn cookie() -> [u8; 256] {
    let path = |key| {
        env::var_os(key)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    // A peer-authenticated server can work without a cookie. The wire
    // format requires the fixed-length field even then.
    read(
        path("PULSE_COOKIE"),
        path("XDG_CONFIG_HOME"),
        env::home_dir(),
    )
    .unwrap_or([0; 256])
}

fn read(
    explicit: Option<PathBuf>,
    config: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<[u8; 256]> {
    // libpulse resolves relative overrides under the Pulse config directory.
    // Do not create a cookie or probe another profile for a missing override.
    let dir = || {
        config
            .filter(|p| p.is_absolute())
            .or_else(|| home.as_ref().map(|h| h.join(".config")))
            .map(|p| p.join("pulse"))
    };
    if let Some(path) = explicit {
        return if path.is_absolute() {
            file(&path)
        } else {
            file(&dir()?.join(path))
        };
    }
    file(&dir()?.join("cookie")).or_else(|| file(&home?.join(".pulse-cookie")))
}

fn file(path: &Path) -> Option<[u8; 256]> {
    let before = fs::metadata(path).ok()?;
    let mut data = [0; 256];
    if !before.is_file() || before.len() != data.len() as u64 {
        return None;
    }
    // A FIFO or character device substituted after the check must not
    // block session startup or cause us to read from a different file.
    let mut f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let after = f.metadata().ok()?;
    if before.dev() != after.dev() || before.ino() != after.ino() || after.len() != before.len() {
        return None;
    }
    f.read_exact(&mut data).ok()?;
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_and_xdg_cookies_stay_in_their_selected_profile() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("user-config");
        let home = root.path().join("home");
        let get = |file: Option<&str>| {
            read(
                file.map(PathBuf::from),
                Some(config.clone()),
                Some(home.clone()),
            )
        };
        fs::create_dir_all(home.join(".config/pulse")).unwrap();
        fs::write(home.join(".config/pulse/cookie"), [1; 256]).unwrap();
        assert!(get(None).is_none());
        assert_eq!(read(None, None, Some(home.clone())), Some([1; 256]));
        fs::write(home.join(".pulse-cookie"), [2; 256]).unwrap();
        assert_eq!(get(None), Some([2; 256]));
        fs::create_dir_all(config.join("pulse")).unwrap();
        fs::write(config.join("pulse/cookie"), [3; 256]).unwrap();
        assert_eq!(get(None), Some([3; 256]));
        let custom = config.join("pulse/override");
        assert!(get(Some("override")).is_none() && !custom.exists());
        fs::write(&custom, [4; 257]).unwrap();
        assert!(get(Some("override")).is_none());
        fs::write(&custom, [4; 256]).unwrap();
        assert_eq!(get(Some("override")), Some([4; 256]));
        assert_eq!(get(custom.to_str()), Some([4; 256]));
    }
}
