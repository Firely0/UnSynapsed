//! Wi-Fi lights use catalog product IDs without a USB endpoint.

/// The Aether Light Strip, the only light with a configurable LED chain.
pub const STRIP: u16 = 0x310;

pub fn supported(pid: u16) -> bool {
    pid == 0x30c || supports_stream(pid)
}

/// Key Light Chroma has controls but cannot start an Aether stream.
pub fn supports_stream(pid: u16) -> bool {
    matches!(pid, 0x30d..=0x310 | 0x316 | 0x317)
}
