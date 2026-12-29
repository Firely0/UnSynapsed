//! Local desktop services reached over the current user's Unix sockets.
use rustix::{
    net::{self, AddressFamily, SocketAddrUnix, SocketFlags, SocketType, sockopt::socket_peercred},
    process::{Pid, geteuid},
};
use std::{
    fs,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::Path,
};

/// Check both the socket file and the actual peer before any protocol
/// bytes are sent. Leave the stream nonblocking for callers with a deadline.
pub fn socket(path: &Path) -> Option<(UnixStream, Pid)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_socket() || meta.uid() != geteuid().as_raw() {
        return None;
    }
    let fd = net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )
    .ok()?;
    net::connect(&fd, &SocketAddrUnix::new(path).ok()?).ok()?;
    let peer = socket_peercred(&fd).ok()?;
    (peer.uid == geteuid()).then(|| (UnixStream::from(fd), peer.pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, net::UnixListener};

    #[test]
    fn only_the_direct_user_socket_returns_verified_peer_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("server");
        let alias = temp.path().join("alias");
        assert!(socket(&path).is_none());
        let listener = UnixListener::bind(&path).unwrap();
        symlink(&path, &alias).unwrap();
        assert!(socket(&alias).is_none());
        let (_, pid) = socket(&path).unwrap();
        assert_eq!(pid, rustix::process::getpid());
        drop(listener);
        assert!(socket(&path).is_none());
    }
}
