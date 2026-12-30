//! A live evdev descriptor can outlast the path and permission used to
//! open it. Never follow a replacement path or keep consuming a revoked
//! interface until the next physical reconnect.
use super::*;
use std::{ffi::CString, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct NodeId(u64, u64, u64);

impl NodeId {
    pub(super) fn of(file: &File) -> io::Result<Self> {
        Ok(Self::metadata(&file.metadata()?))
    }

    pub(super) fn metadata(m: &fs::Metadata) -> Self {
        Self(m.dev(), m.ino(), m.rdev())
    }
}

pub(super) struct Identity {
    id: NodeId,
    path: PathBuf,
    name: CString,
}

impl Identity {
    pub(super) fn checked(unit: units::Unit, file: &File) -> Result<Self> {
        Self::checked_source(units::sysfs::Input::usb(unit)?, file)
    }

    pub(super) fn checked_source(source: units::sysfs::Input, file: &File) -> Result<Self> {
        let id = NodeId::of(file)?;
        let sys = Path::new("/sys/dev/char")
            .join(format!("{}:{}", libc::major(id.2), libc::minor(id.2)))
            .canonicalize()?;
        ensure!(source.hid(&sys).is_some(), "Input device changed");
        let node = sys
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| numbered(s, "event"))
            .context("Input device changed")?;
        let path = Path::new("/dev/input").join(node);
        let name = CString::new(path.as_os_str().as_encoded_bytes())?;
        let result = Self { id, path, name };
        ensure!(result.current(), "Input device changed");
        Ok(result)
    }

    pub(super) fn current(&self) -> bool {
        self.path.symlink_metadata().is_ok_and(|m| {
            m.file_type().is_char_device()
                && NodeId::metadata(&m) == self.id
                // SAFETY: name is a fixed, NUL-terminated path. This checks
                // the caller's access without reading any input events.
                && unsafe { libc::access(self.name.as_ptr(), libc::R_OK) } == 0
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_number_reuse_cannot_inherit_the_open_descriptor() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("event18");
        let file = File::create_new(&path)?;
        let original = NodeId::of(&file)?;
        assert!(NodeId::metadata(&path.symlink_metadata()?) == original);
        fs::rename(&path, root.path().join("retired"))?;
        let new = File::create_new(&path)?;
        assert!(NodeId::of(&new)? != original);
        assert!(NodeId::of(&file)? == original);
        Ok(())
    }
}
