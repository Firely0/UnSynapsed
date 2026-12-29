//! All Chroma sockets are loopback only. Optionally accept TLS with a
//! locally configured certificate. No trust-store changes, DNS overrides,
//! outgoing requests or vendor credentials.
use super::http::IO_LIMIT;
use std::{
    io::{self, Read},
    path::Path,
    sync::Arc,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        crypto::ring,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    },
};
use zeroize::Zeroizing;

pub(super) const TLS_DIR: &str = "UNSYNAPSED_CHROMA_TLS_DIR";

pub(super) trait Stream: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Stream for T {}

#[derive(Clone, Default)]
pub(super) struct Transport(Option<TlsAcceptor>);

impl Transport {
    pub(super) fn configured() -> io::Result<Self> {
        let Some(dir) = std::env::var_os(TLS_DIR) else {
            return Ok(Self::default());
        };
        Self::local(Path::new(&dir))
    }
    pub(super) fn local(dir: &Path) -> io::Result<Self> {
        if !dir.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(windows)]
        if !matches!(dir.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Same operator-supplied path for the chain and the corresponding
        // key. The runtime never chooses a path from a game or its metadata.
        let read = |name: &str| -> io::Result<_> {
            const MAX: u64 = 128 * 1024;
            let path = dir.join(name);
            let info = path.symlink_metadata()?;
            if !info.is_file() || info.len() > MAX {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let mut bytes = Zeroizing::new(Vec::with_capacity(info.len() as usize));
            std::fs::File::open(path)?
                .take(MAX + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 != info.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(bytes)
        };
        let chain = CertificateDer::pem_slice_iter(&read("cert.pem")?)
            .collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::other)?;
        let key = PrivateKeyDer::from_pem_slice(&read("key.pem")?).map_err(io::Error::other)?;
        // Keep the application's existing ring backend for loopback TLS.
        #[expect(
            deprecated,
            reason = "ring has no post-quantum exchange; local SDK clients use standard TLS 1.2/1.3"
        )]
        let provider = ring::default_provider();
        let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(io::Error::other)?;
        config.alpn_protocols.push(b"http/1.1".to_vec());
        Ok(Self(Some(TlsAcceptor::from(Arc::new(config)))))
    }
    pub(super) fn secure(&self) -> bool {
        self.0.is_some()
    }
    pub(super) async fn accept(&self, socket: TcpStream) -> io::Result<Box<dyn Stream>> {
        if !socket.peer_addr()?.ip().is_loopback() || !socket.local_addr()?.ip().is_loopback() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        socket.set_nodelay(true)?;
        match &self.0 {
            Some(tls) => Ok(Box::new(timeout(IO_LIMIT, tls.accept(socket)).await??)),
            None => Ok(Box::new(socket)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bad_material_is_rejected_before_any_listener_can_downgrade_to_plaintext() {
        assert!(Transport::local(Path::new("relative")).is_err());
        let dir = tempfile::tempdir().unwrap();
        assert!(Transport::local(dir.path()).is_err());
        std::fs::write(dir.path().join("cert.pem"), "invalid").unwrap();
        std::fs::write(dir.path().join("key.pem"), "invalid").unwrap();
        assert!(Transport::local(dir.path()).is_err());
    }
}
