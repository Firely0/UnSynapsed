//! Wired Kraken USB controllers. Synapse builds 37-byte command buffers.
//! The controller's report descriptor determines how much crosses the wire.
//! USB and HID dumps: openrazer/openrazer issues 2472 (TE), 2157 (Kitty V2),
//! 2016 (V3 HyperSense), 2046 (Kitty V2 Pro) and 2434 (V4 X).
use super::{Device, Reports, idle};
use crate::catalog::kraken::INLINE;
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Copy)]
enum Format {
    Bytes,
    Nibbles,
}

// Per-product getExtendedFirmwareVersion. Synapse middleware chunks 7653
// and 8093 call different decoders in module 7750. V4 X inlines the latter.
// https://apps.razer.com/synapse/products/1312/mw/911.e50ba304d96b9381c559.js
fn format(pid: u16) -> Option<Format> {
    match pid {
        INLINE | 0x526 | 0x527 => Some(Format::Bytes),
        0x521 | 0x533 | 0x537 | 0x549 | 0x554 | 0x560 | 0x56d => Some(Format::Nibbles),
        _ => None,
    }
}

pub fn registered(pid: u16) -> bool {
    format(pid).is_some()
}

pub(in crate::catalog) fn firmware(pid: u16) -> Result<[u8; 4]> {
    let format = format(pid).context("Unknown USB headset")?;
    let mut io = open(pid, true)?;
    version(&mut io, format)
}

fn version(io: &mut dyn Reports, format: Format) -> Result<[u8; 4]> {
    let mut request = [0; 37];
    request[..5].copy_from_slice(&[4, 0x20, 2, 0, 0x30]);
    let mut sample = || -> Result<[u8; 2]> {
        idle(io)?;
        io.output(&request)?;
        std::thread::sleep(std::time::Duration::from_millis(25));
        let reply = io.input(150)?;
        ensure!(
            matches!(reply.len(), 23 | 33) && reply[0] == 5,
            "Missing or malformed headset version"
        );
        Ok([reply[2], reply[1]])
    };
    // Report 05 has no transaction ID or register echo.
    let pair = sample()?;
    ensure!(
        pair != [0; 2] && pair != [255; 2] && sample()? == pair,
        "Invalid or changing headset version"
    );
    idle(io)?;
    let [hi, lo] = pair;
    Ok(match format {
        Format::Bytes => [hi, lo, 0, 0],
        Format::Nibbles => [hi >> 4, hi & 15, lo >> 4, lo & 15],
    })
}

// HID report lengths include the leading report ID. Do not infer the
// length of report 04 from a different report on the same interface.
#[derive(Clone, Copy, Default)]
struct Globals {
    id: u8,
    size: usize,
    count: usize,
}

struct Lengths {
    input: [usize; 256],
    output: [usize; 256],
}

impl Lengths {
    fn parse(bytes: &[u8]) -> Result<Self> {
        Self::parse_for(bytes, &[4, 5, 64, 65, 96, 97, 112, 113])
    }
    fn parse_for(mut bytes: &[u8], byte_aligned: &[usize]) -> Result<Self> {
        let mut sizes = Self {
            input: [0; 256],
            output: [0; 256],
        };
        let mut g = Globals::default();
        let mut saved = Vec::new();
        while let Some((&tag, rest)) = bytes.split_first() {
            let n = [0, 1, 2, 4][(tag & 3) as usize];
            let item = rest.get(..n).context("Short headset descriptor")?;
            bytes = &rest[n..];
            let value = item
                .iter()
                .rev()
                .fold(0usize, |v, b| v << 8 | usize::from(*b));
            match tag {
                0x75..=0x77 => g.size = value,
                0x85 if value != 0 => g.id = item[0],
                0x95..=0x97 => g.count = value,
                0xa4 if saved.len() < 8 => saved.push(g),
                0xb4 => g = saved.pop().context("Unbalanced headset descriptor")?,
                0x81..=0x83 | 0x91..=0x93 => {
                    let table = if tag & 0x10 == 0 {
                        &mut sizes.input
                    } else {
                        &mut sizes.output
                    };
                    let bits = &mut table[g.id as usize];
                    ensure!(
                        g.id != 0 && g.size > 0 && g.count > 0,
                        "Missing headset report size"
                    );
                    *bits = bits.saturating_add(g.size.saturating_mul(g.count));
                    ensure!(*bits <= 63 * 8, "Oversized headset report");
                }
                0xfe | 0x84..=0x87 | 0xa4 => bail!("Unsupported headset descriptor"),
                _ => (),
            }
        }
        ensure!(saved.is_empty(), "Unbalanced headset descriptor");
        for (id, n) in sizes
            .input
            .iter_mut()
            .enumerate()
            .chain(sizes.output.iter_mut().enumerate())
        {
            if *n != 0 {
                if byte_aligned.contains(&id) {
                    ensure!(n.is_multiple_of(8), "Incomplete USB headset report");
                }
                *n = 1 + n.div_ceil(8);
            }
        }
        Ok(sizes)
    }
}

// Both MXIC generations send 64 bytes in each direction. The report
// number is part of the route, not a choice between available sizes.
pub(in crate::catalog) fn mxic_reports(bytes: &[u8], report: u8) -> Result<bool> {
    let id = usize::from(report);
    let lengths = Lengths::parse_for(bytes, &[id])?;
    Ok(lengths.input[id] == 64 && lengths.output[id] == 64)
}

pub(in crate::catalog) struct Endpoint {
    io: Box<dyn Reports>,
    sizes: Lengths,
    pid: u16,
    version_only: bool,
    padded: bool,
}

pub(in crate::catalog) fn open(pid: u16, version_only: bool) -> Result<Endpoint> {
    ensure!(registered(pid), "Unknown wired headset");
    let interface = if pid == INLINE { 5 } else { 3 };
    if !version_only {
        ensure!(
            matches!(Device::route(pid)?, (Device::Kraken(_), Some(3), _)),
            "No lighting on this USB controller"
        );
    }
    #[cfg(not(target_os = "macos"))]
    let (io, sizes) = {
        let device = crate::catalog::audio::open_usb(pid, interface)?;
        let mut data = [0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
        let n = device.get_report_descriptor(&mut data)?;
        (Box::new(device), Lengths::parse(&data[..n])?)
    };
    #[cfg(target_os = "macos")]
    let (io, sizes) = {
        let device = crate::mac::Interrupt::open(pid, interface)?;
        let sizes = Lengths::parse(&device.descriptor()?)?;
        (Box::new(super::MacReports::Interrupt(device)), sizes)
    };
    Ok(Endpoint {
        io,
        sizes,
        pid,
        version_only,
        padded: cfg!(windows),
    })
}

impl Endpoint {
    // AudioKrystalT3 aliases Force Chroma to the T2 Chroma status
    // command, distinct from the region brightness report (40/02).
    #[cfg(any(windows, test))]
    pub(in crate::catalog) fn force_chroma(&mut self, write: Option<bool>) -> Result<bool> {
        ensure!(
            self.pid == 0x56d && !self.version_only,
            "Unsupported headset control"
        );
        idle(self)?;
        let mut data = [0; 37];
        data[0] = 0x40;
        if let Some(enabled) = write {
            data[1] = 4;
            data[3] = u8::from(enabled);
            crate::catalog::scenes::require_management()?;
            self.output(&data)?;
            std::thread::sleep(std::time::Duration::from_millis(30));
            return Ok(enabled);
        }
        data[1] = 0x84;
        self.output(&data)?;
        let reply = self.input(150)?;
        ensure!(
            reply.len() == 13 && reply[..2] == [0x41, 0x84] && reply[3] <= 1,
            "Invalid lighting control reply"
        );
        Ok(reply[3] == 1)
    }

    fn lengths(&self, id: u8) -> Result<(usize, usize)> {
        let output = self.sizes.output[usize::from(id)];
        let reply = id.checked_add(1).context("Invalid headset ID")?;
        let input = self.sizes.input[usize::from(reply)];
        let known = match (self.version_only, id, self.pid) {
            (true, 4, INLINE | 0x521 | 0x526 | 0x527 | 0x537 | 0x560) => {
                (output, input) == (37, 33)
            }
            (true, 4, 0x533 | 0x549 | 0x554 | 0x56d) => (output, input) == (27, 23),
            (false, 64, 0x533 | 0x549 | 0x56d) => (output, input) == (13, 13),
            (false, 64, 0x554) => (output, input) == (15, 15),
            (false, 64, 0x537) => (output, input) == (9, 9),
            (false, 64, 0x521 | 0x526) => {
                matches!((output, input), (9, 9) | (13, 13) | (15, 15) | (37, 33))
            }
            (false, 96, 0x533) => (output, input) == (37, 37),
            // AudioKrystalT2 uses a zero-filled 37-byte command. Require
            // both report IDs and enough space for the entire five-byte
            // payload. Only descriptor-declared padding can vary.
            (false, 112, 0x533 | 0x549) => (5..=37).contains(&output) && (5..=37).contains(&input),
            _ => false,
        };
        ensure!(known, "Unexpected USB headset report sizes");
        Ok((output, input))
    }
}

impl Reports for Endpoint {
    fn feature(&mut self, _: &mut [u8], _: bool) -> Result<()> {
        bail!("Unexpected headset feature report")
    }
    fn status(&mut self, _: &mut [u8; 64]) -> Result<()> {
        bail!("Unexpected headset status request")
    }
    fn output(&mut self, data: &[u8]) -> Result<()> {
        ensure!(data.len() == 37, "Invalid USB headset command");
        let (n, _) = self.lengths(data[0])?;
        if data[0] == 112 {
            ensure!(
                matches!(data[..5], [112, 129, 0, 0, 0] | [112, 1, 1, 0..=1, 0..=100])
                    && data[5..].iter().all(|&b| b == 0),
                "Invalid sidetone control or value"
            );
        }
        ensure!(
            !self.version_only
                || (data[..5] == [4, 32, 2, 0, 48] && data[5..].iter().all(|&v| v == 0)),
            "Only the firmware version can be read"
        );
        ensure!(
            data[n..].iter().all(|&v| v == 0),
            "Headset command would be truncated"
        );
        let mut packet = data[..n].to_vec();
        // Windows HID requires the collection maximum, including zero
        // padding. hidraw and IOHID use the individual report length.
        if self.padded {
            packet.resize(*self.sizes.output.iter().max().unwrap(), 0);
        }
        self.io.output(&packet)
    }
    fn input(&mut self, timeout: i32) -> Result<Vec<u8>> {
        let mut bytes = self.io.input(timeout)?;
        if let Some(&id) = bytes.first() {
            let (_, n) = self.lengths(id.checked_sub(1).context("Unnumbered headset reply")?)?;
            ensure!(
                bytes.len() == n
                    || (self.padded
                        && bytes.len() == *self.sizes.input.iter().max().unwrap()
                        && bytes[n..].iter().all(|&v| v == 0)),
                "Incorrect headset reply length"
            );
            bytes.truncate(n);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{cosplay, kraken, tests::Script};
    use super::*;
    use crate::catalog::{PRODUCTS, Value};

    // Minimal descriptors retaining the relevant ID, size and count items.
    // The larger V3/V4 controller also has a 62-byte report 01. Windows
    // presents this as the entire collection's transfer size.
    fn fixture(pid: u16, padded: bool, version_only: bool, script: Script) -> Endpoint {
        let mut desc = vec![0x05, 12, 0x09, 1, 0xa1, 1, 0x75, 8];
        let mut pair = |id, out, input| {
            desc.extend([
                0x85,
                id,
                0x95,
                out,
                0x91,
                2,
                0x85,
                id + 1,
                0x95,
                input,
                0x81,
                2,
            ]);
        };
        if matches!(pid, 0x533 | 0x549 | 0x554 | 0x56d) {
            pair(4, 26, 22);
            let n = if pid == 0x554 { 14 } else { 12 };
            pair(64, n, n);
            if pid == 0x533 {
                pair(96, 36, 36);
            }
            desc.extend([0x85, 1, 0x95, 61, 0x91, 2, 0x81, 2]);
        } else {
            pair(4, 36, 32);
            match pid {
                INLINE => (),
                0x521 | 0x526 => pair(64, 36, 32),
                0x527 | 0x537 | 0x560 => pair(64, 8, 8),
                _ => panic!("Unexpected wired route"),
            }
        }
        desc.push(0xc0);
        Endpoint {
            pid,
            padded,
            version_only,
            sizes: Lengths::parse(&desc).unwrap(),
            io: Box::new(script),
        }
    }

    #[test]
    fn sidetone_reports_require_exact_descriptors_and_the_paired_kraken() -> Result<()> {
        for padded in [false, true] {
            for (output, input) in [(5, 5), (9, 11), (37, 37)] {
                let mut script = Script::default();
                script.expect(&[112, 129], if padded { 62 } else { output });
                script.respond(&[113, 129, 0, 1, 15], if padded { 62 } else { input });
                let mut device = fixture(0x533, padded, false, script);
                assert!(device.lengths(112).is_err());
                device.sizes.output[112] = output;
                device.sizes.input[113] = input;
                assert_eq!(
                    super::super::monitor::read(0x533, &mut device)?
                        .field(super::super::Setting::SideLevel)?,
                    Value::MonitorLevel(15)
                );
                let mut malformed = [0; 37];
                malformed[..5].copy_from_slice(&[112, 1, 1, 1, 101]);
                assert!(device.output(&malformed).is_err());
                device.sizes.output[112] = 4;
                assert!(device.lengths(112).is_err());
                device.sizes.output[112] = 37;
                device.sizes.input[113] = 38;
                assert!(device.lengths(112).is_err());
            }
        }
        for (pid, version_only) in [(0x56d, false), (0x554, false), (0x549, true)] {
            let mut device = fixture(pid, false, version_only, Script::default());
            device.sizes.output[112] = 37;
            device.sizes.input[113] = 37;
            assert!(device.lengths(112).is_err());
        }
        Ok(())
    }

    #[test]
    fn lighting_handoff_keeps_the_wired_owner_read_only() -> Result<()> {
        let mut script = Script::default();
        script.expect(&[64, 132], 13);
        script.respond(&[65, 132, 0, 1], 13);
        let mut device = fixture(0x56d, false, false, script);
        let blocked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        crate::catalog::scenes::with_management(&blocked, || {
            assert!(device.force_chroma(Some(false)).is_err());
            assert!(device.force_chroma(None)?);
            Ok(())
        })
    }

    #[test]
    fn only_the_v4_x_uses_wired_force_chroma_status() -> Result<()> {
        for (padded, width) in [(true, 62), (false, 13)] {
            let mut script = Script::default();
            script.expect(&[64, 4, 0, 1], width);
            script.expect(&[64, 132], width);
            script.respond(&[65, 132, 0, 1], width);
            let mut device = fixture(0x56d, padded, false, script);
            device.force_chroma(Some(true))?;
            assert!(device.force_chroma(None)?);
        }
        for reply in [[65, 130, 0, 1], [65, 132, 0, 2]] {
            let mut script = Script::default();
            script.expect(&[64, 132], 13);
            script.respond(&reply, 13);
            assert!(
                fixture(0x56d, false, false, script)
                    .force_chroma(None)
                    .is_err()
            );
        }
        for (pid, version_only) in [(0x549, false), (0x56d, true)] {
            assert!(
                fixture(pid, false, version_only, Script::default())
                    .force_chroma(Some(false))
                    .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn exact_version_frames_and_decoder_are_model_specific() -> Result<()> {
        for (pid, out, input, want) in [
            (0x520, 37, 33, [18, 52, 0, 0]),
            (0x521, 37, 33, [1, 2, 3, 4]),
            (0x526, 37, 33, [18, 52, 0, 0]),
            (0x527, 37, 33, [18, 52, 0, 0]),
            (0x533, 27, 23, [1, 2, 3, 4]),
            (0x537, 37, 33, [1, 2, 3, 4]),
            (0x549, 27, 23, [1, 2, 3, 4]),
            (0x554, 27, 23, [1, 2, 3, 4]),
            (0x560, 37, 33, [1, 2, 3, 4]),
            (0x56d, 27, 23, [1, 2, 3, 4]),
        ] {
            let p = &PRODUCTS[&pid];
            assert_eq!(p.interface, Some(if pid == INLINE { 5 } else { 3 }));
            assert_eq!((p.model, p.variant, p.family), (pid, "Main", "Audio"));
            for padded in [false, true] {
                let large = padded && out == 27;
                let mut raw = Script::default();
                for _ in 0..2 {
                    raw.expect(&[4, 32, 2, 0, 48], if large { 62 } else { out });
                    raw.respond(&[5, 0x34, 0x12], if large { 62 } else { input });
                }
                let mut io = fixture(pid, padded, true, raw);
                assert_eq!(version(&mut io, format(pid).unwrap())?, want);
            }
        }
        for pid in [0, 0x501, 0x510, 0x52d, 0x555, 0x567, 0x568, 0x5a4] {
            assert!(!registered(pid));
        }
        Ok(())
    }

    #[test]
    fn firmware_allows_only_one_exact_read_command_and_consistent_replies() {
        let mut io = fixture(INLINE, false, true, Script::default());
        for prefix in [
            [4, 64, 1, 18, 119],
            [4, 32, 2, 0, 49],
            [4, 32, 22, 127, 0],
            [4, 0, 2, 0, 48],
            [64, 2, 0, 0, 0],
            [255, 0, 0, 0, 0],
        ] {
            let mut data = [0; 37];
            data[..5].copy_from_slice(&prefix);
            assert!(io.output(&data).is_err());
        }
        for (id, len, first, second) in [
            (5, 33, [0, 0], None),
            (5, 33, [255, 255], None),
            (5, 33, [3, 2], Some([4, 2])),
            (5, 32, [2, 1], None),
            (5, 34, [2, 1], None),
            (5, 23, [2, 1], None),
            (65, 33, [2, 1], None),
        ] {
            let mut raw = Script::default();
            for [lo, hi] in [Some(first), second].into_iter().flatten() {
                raw.expect(&[4, 32, 2, 0, 48], 37);
                raw.respond(&[id, lo, hi], len);
            }
            let mut io = fixture(INLINE, true, true, raw);
            assert!(version(&mut io, Format::Bytes).is_err());
        }
    }

    #[test]
    fn brightness_uses_the_actual_collection_and_report_lengths() -> Result<()> {
        for (pid, region, out, input) in [
            (0x521, Some(4), 37, 33),
            (0x526, None, 37, 33),
            (0x537, Some(15), 9, 9),
            (0x533, Some(1), 13, 13),
            (0x549, Some(1), 13, 13),
            (0x554, Some(1), 15, 15),
            (0x56d, Some(1), 13, 13),
        ] {
            assert_eq!(Device::route(pid)?.0, Device::Kraken(region));
            for padded in [false, true] {
                let (out, input) = match (padded, out) {
                    (true, 9) => (37, 33),
                    (true, 13 | 15) => (62, 62),
                    _ => (out, input),
                };
                let mut raw = Script::default();
                if let Some(zone) = region {
                    raw.expect(&[64, 2, 0, zone, 71], out);
                    raw.expect(&[64, 130, zone], out);
                    raw.respond(&[65, 130, 0, zone, 71], input);
                } else {
                    raw.expect(&[64, 2, 0, 71], out);
                    raw.expect(&[64, 130], out);
                    raw.respond(&[65, 130, 0, 71], input);
                }
                let mut io = fixture(pid, padded, false, raw);
                kraken(&mut io, region, Some(71))?;
                assert_eq!(kraken(&mut io, region, None)?, 71);
            }
        }
        let mut raw = Script::default();
        raw.expect(&[64, 129, 0, 1], 15);
        raw.respond(&[65, 129, 0, 1, 3, 0], 15);
        let mut io = fixture(0x554, false, false, raw);
        assert_eq!(cosplay::read(&mut io)?, Value::Effect(3, [0; 3]));
        Ok(())
    }

    #[test]
    fn hypersense_preserves_the_checksum_and_requires_its_own_report() -> Result<()> {
        for padded in [false, true] {
            let mut raw = Script::default();
            let len = if padded { 62 } else { 37 };
            let mut request = [0; 37];
            request[..2].copy_from_slice(&[96, 139]);
            request[36] = 117;
            raw.expect(&request, len);
            raw.respond(&[97, 139, 0, 0, 1, 3], len);
            let mut io = fixture(0x533, padded, false, raw);
            assert_eq!(
                super::super::hyper_sense(&mut io, None)?,
                Some(Value::Haptics {
                    enabled: true,
                    level: 3
                })
            );
            for pid in [0x520, 0x549, 0x554, 0x56d] {
                let mut io = fixture(pid, padded, false, Script::default());
                assert!(io.output(&request).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn reject_truncation_unknown_sizes_and_nonzero_padding() {
        let mut io = fixture(0x533, false, false, Script::default());
        let mut packet = [0; 37];
        packet[..4].copy_from_slice(&[64, 2, 0, 1]);
        packet[13] = 1;
        assert!(io.output(&packet).is_err());
        packet[13] = 0;
        io.sizes.input[65] = 9;
        assert!(io.output(&packet).is_err());
        io.sizes.input[65] = 0;
        assert!(io.output(&packet).is_err());
        for (padded, n, dirty) in [(false, 62, false), (true, 61, false), (true, 62, true)] {
            let mut raw = Script::default();
            let mut bytes = vec![0; n];
            bytes[0] = 65;
            bytes[n - 1] = dirty as u8;
            raw.respond(&bytes, n);
            assert!(fixture(0x533, padded, false, raw).input(150).is_err());
        }
        for desc in [
            &[0x85][..],
            &[0xfe, 0, 0],
            &[0xb4],
            &[0x81, 0],
            &[0x75, 8, 0x95, 64, 0x85, 5, 0x81, 2],
            &[0x75, 1, 0x95, 1, 0x85, 5, 0x81, 2],
        ] {
            assert!(Lengths::parse(desc).is_err());
        }
    }
}
