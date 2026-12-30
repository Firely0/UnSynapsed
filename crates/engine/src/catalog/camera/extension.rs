//! Bind every eight-byte image or version query to the exact model's
//! extension. No probing other units if this GUID or selector is missing.
use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Extension {
    Image,
    V2Pro,
    V2X,
}

impl Extension {
    // RzNative_GenericCamera 1.0.36.1, 0E0A transport at RVA 52f30.
    // The descriptor's GUID bytes are RAZER_USBCAM_EXT. SET and GET
    // both use selector 1. The 0E0C transport in 1.0.35.0 (552f0) instead
    // uses selector 5, including focus, noise, metering and mirror.
    pub(super) fn for_pid(pid: u16) -> Result<Self> {
        match pid {
            0x0e03 | 0x0e05 | 0x0e06 | 0x0e08 | 0x0e0b => Ok(Self::Image),
            0x0e0a => Ok(Self::V2Pro),
            0x0e0c => Ok(Self::V2X),
            _ => bail!("Unknown camera"),
        }
    }

    pub(super) fn guid(self) -> u128 {
        match self {
            Self::Image => 0x23e49ed0_1178_4f31_ae52_d2fb8a8d3b48,
            Self::V2Pro => 0x455a4152_5f52_5355_4243_414d5f455854,
            Self::V2X => 0x0fb885c3_68c2_4547_90f7_8f47579d95fc,
        }
    }

    // UVC descriptors encode the first three GUID fields little endian.
    pub(super) fn bytes(self) -> [u8; 16] {
        let mut bytes = self.guid().to_be_bytes();
        bytes[..4].reverse();
        bytes[4..6].reverse();
        bytes[6..8].reverse();
        bytes
    }

    pub(super) fn selectors(self) -> (u8, u8) {
        match self {
            Self::Image => (1, 2),
            Self::V2Pro => (1, 1),
            Self::V2X => (5, 5),
        }
    }
}

// GetFirmwareVersion in RzNative_0E08 1.0.16.0 and GenericCamera 1.0.35.0
// and 1.0.36.1. The V2 Pro override at 51fe0 uses A0 03 and returns
// bytes 2–5 via the very same extension as its image controls.
// UVC SET_CUR submits a version query. GET_CUR fetches its reply. No
// fallback between models, camera initialization script or settings write.
pub(super) fn firmware(
    pid: u16,
    exchange: impl FnOnce(Extension, [u8; 8]) -> Result<[u8; 8]>,
) -> Result<[u8; 4]> {
    let query = match pid {
        0x0e08 | 0x0e0b => [0xc0, 3, 1, 0, 0, 0, 0, 0],
        0x0e0a => [0xa0, 3, 0, 0, 0, 0, 0, 0],
        0x0e0c => [1, 0, 0, 0, 0, 0, 0, 0],
        _ => bail!("Unsupported camera firmware query"),
    };
    let reply = exchange(Extension::for_pid(pid)?, query)?;
    let [status, _, major, minor, internal, reserved, _, _] = reply;
    ensure!(status == 0, "Camera rejected the firmware query");
    let version = [major, minor, internal, reserved];
    ensure!(
        version != [0; 4] && version != [255; 4],
        "Camera did not report a firmware version"
    );
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_queries_use_only_the_model_specific_guid_selectors_and_packet() {
        let image = [
            0xd0, 0x9e, 0xe4, 0x23, 0x78, 0x11, 0x31, 0x4f, 0xae, 0x52, 0xd2, 0xfb, 0x8a, 0x8d,
            0x3b, 0x48,
        ];
        let v2x = [
            0xc3, 0x85, 0xb8, 0x0f, 0xc2, 0x68, 0x47, 0x45, 0x90, 0xf7, 0x8f, 0x47, 0x57, 0x9d,
            0x95, 0xfc,
        ];
        for (pid, guid, selectors, packet) in [
            (0x0e08, image, (1, 2), [0xc0, 3, 1, 0, 0, 0, 0, 0]),
            (
                0x0e0a,
                *b"RAZER_USBCAM_EXT",
                (1, 1),
                [0xa0, 3, 0, 0, 0, 0, 0, 0],
            ),
            (0x0e0b, image, (1, 2), [0xc0, 3, 1, 0, 0, 0, 0, 0]),
            (0x0e0c, v2x, (5, 5), [1, 0, 0, 0, 0, 0, 0, 0]),
        ] {
            assert_eq!(
                super::super::firmware_supported(pid),
                cfg!(any(windows, target_os = "linux"))
            );
            let result = firmware(pid, |xu, request| {
                assert_eq!(xu.bytes(), guid);
                assert_eq!(xu.selectors(), selectors);
                assert_eq!(request, packet);
                Ok([0, 99, 1, 2, 3, 4, 88, 77])
            });
            assert_eq!(result.unwrap(), [1, 2, 3, 4]);
        }
    }

    #[test]
    fn rejects_unsupported_models_failed_queries_and_missing_versions() {
        for pid in [0x0e03, 0x0e05, 0x0e06, 0x0e0d, 0xffff] {
            assert!(!super::super::firmware_supported(pid));
            assert!(firmware(pid, |_, _| panic!("unexpected query")).is_err());
        }
        for pid in [0x0e08, 0x0e0a, 0x0e0b, 0x0e0c] {
            assert!(firmware(pid, |_, _| bail!("disconnected")).is_err());
            assert!(firmware(pid, |_, query| Ok(query)).is_err());
            for reply in [
                [0; 8],
                [0, 0, 255, 255, 255, 255, 0, 0],
                [1, 0, 1, 0, 6, 1, 0, 0],
            ] {
                assert!(firmware(pid, |_, _| Ok(reply)).is_err());
            }
        }
    }
}
