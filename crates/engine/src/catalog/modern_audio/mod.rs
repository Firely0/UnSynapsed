//! Model-specific USB audio transports. Synapse selects these in the
//! product's mw entry point. All have 64 bytes including the report ID,
//! but their command headers and checksums differ.
use super::xor;
use crate::{
    catalog::{Control, bands, headset::Setting, listening::Field, noise, oled, power, sidetone},
    link::Transport,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    thread,
    time::{Duration, Instant},
};

mod haptics;
mod lighting;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    BilliePro,
    Billie,
    Odessa,
    Mabel,
    Valkyrie,
    Bastet,
    Airoha,
    Earbuds,
    Kuromi,
    Chroma,
    Jolie,
}

#[derive(Clone, Copy)]
pub(super) struct Model {
    kind: Kind,
    pub(super) interface: i32,
    receiver: bool,
    pid: u16,
}

pub(super) fn model(pid: u16) -> Option<Model> {
    use Kind::*;
    // Each binding selects its own USB interface. Xbox and BLE routes
    // are separate products as far as the transport is concerned.
    let (kind, interface, receiver) = match pid {
        0x567 => (BilliePro, 5, false),
        0x568 => (BilliePro, 4, true),
        0x56b | 0x56c => (Billie, 5, pid == 0x56c),
        0x56e | 0x565 => (Odessa, 3, pid == 0x565),
        0x574 => (Mabel, 3, true),
        0x576 | 0x579 | 0xa4e | 0xa51 | 0x101c => (Valkyrie, 5, false),
        0x577 | 0x57a | 0xa55 | 0xa58 | 0x101b | 0x101e => (Valkyrie, 5, true),
        0x587 | 0x588 => (Bastet, 5, pid == 0x588),
        0x593 | 0x592 => (Airoha, 3, pid == 0x592),
        0xa61 => (Earbuds, 3, true),
        0xa64 | 0xa68 | 0xa6c => (Earbuds, 0, true),
        0xa81 => (Kuromi, 0, true),
        0x5ab | 0x5ad => (Jolie, 0, false),
        0x59f => (Chroma, 0, false),
        0x5b9 => (Chroma, 3, false),
        _ => return None,
    };
    Some(Model {
        kind,
        interface,
        receiver,
        pid,
    })
}

pub(in crate::catalog) fn earbuds(pid: u16) -> bool {
    model(pid).is_some_and(|m| matches!(m.kind, Kind::Earbuds | Kind::Kuromi))
}

// Windows exposes a path per HID collection. The V4 Pro hub keeps both
// report 02 (settings) and 0a (pictures) on FF00:1. Its cable and the
// other protocolAudio headsets below use FF14:1 for report 02.
// USB descriptors in openrazer/openrazer#2960, #2961, #2298, #2974,
// #2699, #2567, #2733 and #2953.
#[cfg(any(test, not(target_os = "macos")))]
pub(super) fn output_usage(pid: u16) -> Option<(u16, u16)> {
    use Kind::*;
    match model(pid)?.kind {
        BilliePro if pid == oled::RECEIVER => Some((0xff00, 1)),
        BilliePro | Billie | Bastet | Odessa | Valkyrie => Some((0xff14, 1)),
        _ => None,
    }
}

pub(in crate::catalog) fn headset_power(pid: u16) -> bool {
    model(pid).is_some_and(Model::has_battery)
}

pub(in crate::catalog) fn modern_receiver(pid: u16) -> bool {
    model(pid).is_some_and(|m| m.receiver)
}

pub(in crate::catalog) fn receiver_online(pid: u16) -> Result<bool> {
    let m = model(pid)
        .filter(|m| m.receiver)
        .context("No audio receiver")?;
    Ok(Headset::open(m)?.exchange(Request::Connected, None)? == 1)
}

pub(in crate::catalog) fn headset_controls(pid: u16, variant: &str) -> Result<Vec<Control>> {
    use Kind::*;
    let m = model(pid).context("Unregistered USB headset")?;
    // Synapse registers two wireless-only products under the receiver ID.
    let separate = m.receiver && !matches!(pid, 0x574 | 0x101e);
    ensure!(
        headset_power(pid) && variant == if separate { "Receiver" } else { "Main" },
        "Wrong USB headset route"
    );
    let mut controls = vec![Control::Battery(31)];
    controls.extend(
        Setting::ALL
            .into_iter()
            .filter(|&s| m.has_assignment(s))
            .map(Control::Headset),
    );
    if m.kind == BilliePro {
        controls.extend([
            Control::Haptics,
            Control::HapticGain,
            Control::HapticProfile,
        ]);
    }
    if matches!(m.kind, BilliePro | Billie | Mabel | Bastet) {
        controls.push(Control::Brightness {
            tx: 31,
            extended: true,
            zone: 0,
        });
    }
    if matches!(m.kind, Billie | Bastet | Odessa) {
        controls.push(Control::DoNotDisturb);
    }
    if matches!(m.kind, BilliePro | Billie | Bastet | Valkyrie) {
        controls.push(Control::GameChat);
    }
    if m.kind == Valkyrie {
        controls.push(Control::HeadsetIndicator(31));
    }
    if m.kind == Airoha {
        controls.push(Control::SilenceDetection);
    }
    controls.push(Control::SilenceTimeout);
    if bands::mic::supports(pid) {
        controls.push(Control::MicEq);
    }
    if bands::modern(pid) || bands::order::supports(pid) {
        controls.push(Control::PlaybackEq);
    }
    Ok(controls)
}

type Frame = [u8; 64];

pub(in crate::catalog) fn validate_display(sent: &Frame, wire: &Frame, width: u8) -> Result<usize> {
    ensure!(
        wire[..6] == [2, 2, 96, 0, 0, 0]
            && wire[7..9] == sent[7..9]
            && wire[63] == 0
            && (wire[62] == 0 || wire[62] == xor(&wire[..62])),
        "Unexpected OLED receiver reply"
    );
    let count = usize::from(wire[6]);
    ensure!(count <= 53, "Invalid display response length");
    if sent[8] < 128 {
        ensure!(
            count == 0 || (wire[6] == sent[6] && wire[9..9 + count] == sent[9..9 + count]),
            "Invalid OLED acknowledgement"
        );
        return Ok(count);
    }
    // The Pro hub can echo the GET request length, e.g. 0 for brightness
    // or 2 for a slot key followed by the 20-byte content identifier.
    // RGBLizard/razer-kraken-v4-pro-linux, captures/oled-custom-upload.
    ensure!(
        width <= 53 && (wire[6] == width || wire[6] == sent[6]),
        "Invalid OLED response size"
    );
    Ok(width.into())
}
fn decode_oled(s: Setting, sent: &Frame, wire: &Frame) -> Result<u16> {
    validate_display(sent, wire, if s == Setting::Dial { 1 } else { 9 })?;
    if sent[8] < 128 {
        return Ok(0);
    }
    if s == Setting::Dial {
        ensure!(s.accepts(wire[9].into()), "Unknown OLED dial mode");
        return Ok(wire[9].into());
    }
    ensure!(
        wire[9..18].iter().all(|&b| b <= 1),
        "Unexpected OLED dial mode list"
    );
    let mask = wire[9..18]
        .iter()
        .enumerate()
        .fold(0u16, |a, (i, &b)| a | (u16::from(b) << i));
    ensure!(s.accepts(mask), "Empty OLED dial mode list");
    Ok(mask)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Request {
    Assign(Setting),
    Display(oled::Setting),
    Connected,
    EarbudMask,
    EarbudLevels,
    Battery,
    Charging,
    Dnd,
    Prompt(u8),
    SideSwitch,
    SideLevel,
    Cancellation,
    Listening(Field),
    MicrophoneJack,
    Balance,
    Indicator,
    Brightness,
    ChromaEnabled,
    ForceChroma,
    ChromaMode,
    ChromaEffect,
    Silence,
    Timeout,
}

impl Model {
    fn has_assignment(self, setting: Setting) -> bool {
        use Kind::*;
        match setting {
            Setting::Button => matches!(self.kind, BilliePro | Billie | Bastet),
            Setting::Roller => self.kind == Valkyrie,
            Setting::Single | Setting::Double | Setting::Hold => self.kind == Airoha,
            Setting::Dial | Setting::Cycle => self.kind == BilliePro && self.receiver,
        }
    }
    fn has_battery(self) -> bool {
        !matches!(
            self.kind,
            Kind::Chroma | Kind::Earbuds | Kind::Kuromi | Kind::Jolie
        )
    }

    pub(super) fn report_id(self) -> u8 {
        if self.kind == Kind::Jolie { 7 } else { 2 }
    }

    // Link's canonical commands are private to the adapter. Do not pass
    // arbitrary commands, selectors or padded bytes through to hardware.
    fn parse(self, p: &[u8; 90]) -> Result<(Request, Option<u16>)> {
        use Kind::*;
        use Request::*;
        ensure!(
            p[..5] == [0, 31, 0, 0, 0] && p[11..88].iter().all(|&b| b == 0),
            "Invalid headset header"
        );
        let k = self.kind;
        let cmd = match p[5..11] {
            [len, 23, op, a, b, 0] if k == BilliePro && self.receiver => {
                let field = oled::Setting::receiver_field(op, len)
                    .context("Unknown receiver display control")?;
                let raw = if len == 2 {
                    u16::from_be_bytes([a, b])
                } else {
                    ensure!(b == 0, "Unexpected screen payload");
                    u16::from(a)
                };
                if op < 128 {
                    // A disabled saver can report a remembered preset, but the
                    // only supported command to turn it off is [0, 0].
                    if field == oled::Setting::Saver && a == 0 {
                        ensure!(b == 0, "Unexpected screen payload");
                    }
                    field.decode(oled::RECEIVER, &p[8..8 + usize::from(len)])?;
                } else {
                    ensure!(raw == 0, "Unexpected screen selector");
                }
                (Display(field), (op < 128).then_some(raw))
            }
            [3, 24, op @ (0x9c | 0x1c), selector, hi, lo] => {
                let setting = *Setting::ALL
                    .get(usize::from(selector))
                    .context("Unknown headset assignment")?;
                let value = u16::from_be_bytes([hi, lo]);
                ensure!(
                    self.has_assignment(setting)
                        && if op == 0x1c {
                            setting.accepts(value)
                        } else {
                            value == 0
                        },
                    "Invalid assignment for this headset"
                );
                (Assign(setting), (op == 0x1c).then_some(value))
            }
            [len, 24, op @ (3 | 4 | 131 | 132), 1, 3, b] if sidetone::supported(self.pid) => {
                let toggle = op & 127 == 4;
                ensure!(
                    if op < 128 {
                        len == 3 && b <= if toggle { 1 } else { 15 }
                    } else {
                        len == 2 && b == 0
                    },
                    "Invalid mic monitoring request"
                );
                (
                    if toggle { SideSwitch } else { SideLevel },
                    (op < 128).then_some(b.into()),
                )
            }
            [5, 24, 147, 0, 0, 0] if k == Jolie => (MicrophoneJack, None),
            [2, 24, op, 1, b, 0] if Field::from_op(self.pid, op & 127).is_some() => {
                let field =
                    Field::from_op(self.pid, op & 127).context("Incorrect audio endpoint")?;
                ensure!(
                    if op < 128 {
                        field.decode(b).is_some_and(|v| field.accepts(v))
                    } else {
                        b == 0
                    },
                    "Invalid audio value"
                );
                (Listening(field), (op < 128).then_some(u16::from(b)))
            }
            [1, 24, op @ (100 | 228), v @ 0..=20, 0, 0]
                if matches!(k, BilliePro | Billie | Bastet | Valkyrie) && (op == 100 || v == 0) =>
            {
                (Balance, (op == 100).then_some(v.into()))
            }
            [1, 24, 0x86, 1, 0, 0] if noise::modern(self.pid) => (Cancellation, None),
            [3, 24, 6, 1, state, level] if noise::writable(self.pid, state, level) => {
                (Cancellation, Some(u16::from_be_bytes([state, level])))
            }
            [n, 24, op, 1, i, on]
                if matches!((k, i), (Valkyrie | Airoha, 0) | (Earbuds | Kuromi, 255))
                    && matches!((n, op, on), (2, 0x90, 0) | (3, 0x10, 0..=1)) =>
            {
                (Prompt(i), (op == 0x10).then_some(u16::from(on)))
            }
            [2, 7, 0x80, 0, 0, 0] if matches!(k, Earbuds | Kuromi) => (EarbudLevels, None),
            [2, 7, 0x80, 0, 0, 0] if self.has_battery() => (Battery, None),
            [2, 7, 0x84, 0, 0, 0] if self.has_battery() => (Charging, None),
            [2, 24, op @ (5 | 0x85), 1, b @ 0..=1, 0]
                if matches!(k, Billie | Bastet | Odessa | Earbuds | Kuromi)
                    && (op == 5 || b == 0) =>
            {
                (Dnd, (op == 5).then_some(b.into()))
            }
            [3, 15, op @ (4 | 0x84), 1, 0, b]
                if matches!(k, BilliePro | Billie | Mabel | Bastet | Chroma | Jolie)
                    && (op == 4 || b == 0) =>
            {
                (Brightness, (op == 4).then_some(b.into()))
            }
            [1, 15, op @ (0x10 | 0x90), b @ 0..=1, 0, 0]
                if cfg!(any(windows, test))
                    && matches!(self.pid, 0x567 | 0x568 | 0x59f)
                    && (op == 0x10 || b == 0) =>
            {
                (ForceChroma, (op == 0x10).then_some(b.into()))
            }
            [1, 0, 0x84, 0, 0, 0] if self.pid == oled::RECEIVER => (ChromaMode, None),
            [1, 0, 4, mode @ (0 | 3), 0, 0] if self.pid == oled::RECEIVER => {
                (ChromaMode, Some(mode.into()))
            }
            [1, 15, 0x82, 0, 0, 0] if self.pid == oled::RECEIVER => (ChromaEffect, None),
            [1, 15, 2, id @ (0..=3 | 8 | 12), 0, 0] if self.pid == oled::RECEIVER => {
                (ChromaEffect, Some(id.into()))
            }
            [1, 7, 0x90, 0, 0, 0] if k == Valkyrie => (Indicator, None),
            [1, 7, 16, b @ 1..=3, 0, 0] if k == Valkyrie => (Indicator, Some((b - 1).into())),
            [2, 7, 0x88, 0, 0, 0] if matches!(k, Airoha | Earbuds | Kuromi | Jolie) => {
                (Silence, None)
            }
            [2, 7, 8, 0, b @ 0..=1, 0] if matches!(k, Airoha | Earbuds | Kuromi | Jolie) => {
                (Silence, Some(b.into()))
            }
            [2, 7, 0x83, 0, 0, 0] if k != Chroma => (Timeout, None),
            [2, 7, 3, hi, lo, 0] if k != Chroma => {
                let seconds = u16::from_be_bytes([hi, lo]);
                ensure!(
                    power::valid_silence_timeout(self.pid, seconds),
                    "Invalid headset timeout"
                );
                (Timeout, Some(seconds))
            }
            _ => bail!("Unsupported USB headset request"),
        };
        Ok(cmd)
    }

    fn feature(self) -> bool {
        matches!(
            self.kind,
            Kind::Earbuds | Kind::Kuromi | Kind::Chroma | Kind::Jolie
        )
    }
    fn v4(self) -> bool {
        self.feature() || self.kind == Kind::Airoha
    }

    fn frame(self, cmd: Request, value: Option<u16>, seq: u8) -> Frame {
        use Request::*;
        let mut wire = [0; 64];
        wire[0] = self.report_id();
        let set = value.is_some();
        let raw = value.unwrap_or_default();
        // The V4 Pro hub can answer its local 0x20 even when the headset
        // has moved to USB. Probe the forwarded endpoint itself. The dock
        // explicitly returns 0xff for 0x21 when the radio link is down.
        // https://github.com/Sebax95/Razer-Kraken-V4-Pro-Battery-Detector-Linux#protocol
        let cmd = match cmd {
            Connected if self.pid == oled::RECEIVER => Battery,
            other => other,
        };
        if self.v4() {
            // rzDevice40 uses bits 5..7 for the target. Airoha overrides
            // the entire transaction ID, including its low five bits.
            wire[2] = match self.kind {
                Kind::Airoha if cmd == Connected => 224,
                Kind::Airoha => 96,
                // The original rzDevice40 status and battery helpers
                // explicitly pass type 0. Kuromi defaults to type 3.
                Kind::Earbuds if matches!(cmd, Connected | EarbudMask | EarbudLevels) => seq,
                Kind::Earbuds | Kind::Kuromi | Kind::Jolie => 96 | seq,
                _ => seq,
            };
            let [hi, lo] = raw.to_be_bytes();
            let args = match cmd {
                Assign(s) => [
                    if set { 3 } else { 2 },
                    24,
                    if set { 0x1c } else { 0x9c },
                    1,
                    s.trigger().expect("validated multi-function press"),
                    lo,
                ],
                Connected | EarbudMask => [1, 24, 154, u8::from(self.kind != Kind::Airoha), 0, 0],
                Battery | EarbudLevels => [0, 7, 128, 0, 0, 0],
                Charging => [2, 7, 132, 0, 0, 0],
                Silence if set => [2, 7, 8, 1, lo, 0],
                Silence => [1, 7, 136, 1, 0, 0],
                Timeout if set => [2, 7, 3, hi, lo, 0],
                Timeout => [0, 7, 131, 0, 0, 0],
                MicrophoneJack => [5, 24, 147, 0, 0, 0],
                Listening(field) => [
                    if set || (field == Field::Gestures || field.input()) {
                        2
                    } else {
                        1
                    },
                    24,
                    if set { field.op() } else { field.op() | 128 },
                    1,
                    lo,
                    0,
                ],
                Cancellation => [
                    if set { 3 } else { 1 },
                    24,
                    if set { 6 } else { 134 },
                    1,
                    hi,
                    lo,
                ],
                SideSwitch | SideLevel => [
                    if set { 3 } else { 2 },
                    24,
                    if cmd == SideSwitch { 4 } else { 3 } | if set { 0 } else { 128 },
                    1,
                    3,
                    lo,
                ],
                Prompt(i) => [
                    if set { 3 } else { 2 },
                    24,
                    if set { 16 } else { 144 },
                    1,
                    i,
                    lo,
                ],
                Dnd if set => [2, 24, 5, 1, lo, 0],
                Dnd => [1, 24, 133, 1, 0, 0],
                Brightness => [3, 15, if set { 4 } else { 132 }, 1, 0, lo],
                ForceChroma => [1, 15, if set { 0x10 } else { 0x90 }, lo, 0, 0],
                Indicator | Display(_) | Balance | ChromaEnabled | ChromaMode | ChromaEffect => {
                    unreachable!()
                }
            };
            wire[6..12].copy_from_slice(&args);
            wire[62] = xor(&wire[3..62]);
        } else if matches!(cmd, ChromaMode | ForceChroma) {
            // AudioBillieT1 uses the local call for hub mode and the
            // forwarded class command for the headset's WDL owner.
            wire[2] = 96;
            wire[6] = 1 + u8::from(set);
            if cmd == ForceChroma {
                wire[7] = 15;
                wire[8] = if set { 0x10 } else { 0x90 };
                wire[9] = if self.receiver { 128 } else { 0 };
            } else {
                wire[8] = if set { 4 } else { 0x84 };
            }
            wire[10] = raw as u8;
            wire[62] = xor(&wire[..62]);
        } else if let Display(field) = cmd {
            wire[2] = 96;
            wire[7] = 23;
            wire[8] = field.op() | if set { 0 } else { 128 };
            if set {
                wire[6] = field.width(oled::RECEIVER);
                if wire[6] == 2 {
                    wire[9..11].copy_from_slice(&raw.to_be_bytes());
                } else {
                    wire[9] = raw as u8;
                }
            }
        } else if let Assign(s @ (Setting::Dial | Setting::Cycle)) = cmd {
            // The OLED receiver uses class 23 directly. Its mode and
            // nine independent flags have no inner header or XOR byte.
            wire[2] = 96;
            wire[7] = 23;
            wire[8] = u8::from(s == Setting::Cycle) | if set { 0 } else { 128 };
            if set && s == Setting::Cycle {
                wire[6] = 9;
                for (index, flag) in wire[9..18].iter_mut().enumerate() {
                    *flag = ((raw >> index) & 1) as u8;
                }
            } else if set {
                wire[6] = 1;
                wire[9] = raw as u8;
            }
        } else {
            // Synapse protocolAudio (chunk 6555). The inner command has
            // its own direction bit, subcommand and argument count.
            wire[2] = if self.kind == Kind::Odessa {
                96 | seq
            } else {
                96
            };
            wire[6] = 4 + u8::from(set);
            wire[9] = if self.receiver && cmd != Connected {
                128
            } else {
                0
            };
            wire[10] = match cmd {
                Assign(Setting::Roller) => 106,
                Assign(Setting::Button) if self.kind == Kind::BilliePro => {
                    wire[12] = 1;
                    94
                }
                // Both directions have the high bit set on Billie T2
                // and Bastet, with distinct opcodes for GET and SET.
                Assign(Setting::Button) => {
                    if set {
                        226
                    } else {
                        227
                    }
                }
                Assign(_) => unreachable!(),
                Connected => 32,
                Battery => 33,
                Charging => 42,
                // AudioBillieT1 and AudioValkyrie select module 60391
                // (5c/dc). BillieT2 and Bastet select 56555 (e5/e4).
                // The common SET path sets the high bit for 5c.
                Balance if matches!(self.kind, Kind::BilliePro | Kind::Valkyrie) => 0x5c,
                Balance => {
                    if set {
                        228
                    } else {
                        229
                    }
                }
                Listening(Field::Call) => 93,
                Listening(Field::Latency) => 95,
                Listening(_) => unreachable!(),
                Cancellation => 18,
                SideSwitch => 24,
                SideLevel => 25,
                Prompt(_) => 101,
                Dnd => 39,
                Indicator => 102,
                Brightness => 65,
                ChromaEnabled => 67,
                ChromaEffect => 64,
                Timeout => 44,
                Silence | MicrophoneJack | Display(_) | ChromaMode | ForceChroma | EarbudMask
                | EarbudLevels => {
                    unreachable!()
                }
            };
            if cmd == Cancellation && set {
                wire[6] = 6;
                wire[10] |= 128;
                wire[12] = 2;
                wire[13..15].copy_from_slice(&raw.to_be_bytes());
                // 101B has four ANC levels. Ambient takes a fixed argument
                // but reads back the retained ANC level, even in Ambient.
                if self.pid == 0x101b && wire[13] == noise::AMBIENT {
                    wire[14] = 1;
                }
            } else if let Prompt(index) = cmd {
                // protocolAudio includes the index in both directions.
                wire[6] += 1;
                wire[12] = 1 + u8::from(set);
                wire[13] = index;
                if set {
                    wire[10] |= 128;
                    wire[14] = raw as u8;
                }
            } else if set {
                wire[10] |= 128;
                wire[12] = 1;
                wire[13] = if cmd == Timeout {
                    (raw / 60) as u8
                } else {
                    raw as u8
                };
            }
            wire[62] = xor(&wire[..62]);
        }
        wire
    }

    // protocolAudio wraps a second command in class 0. The outer reply
    // can be 00 or 80. Neither replaces the inner 01 response role.
    // https://github.com/Sapd/HeadsetControl/pull/587
    // https://github.com/openrazer/openrazer/pull/2974
    // https://github.com/RGBLizard/razer-kraken-v4-pro-linux/blob/main/docs/PROTOCOL.md
    fn audio_reply(self, sent: &Frame, wire: &Frame, count: u8) -> Result<()> {
        // V2 HyperSpeed wired firmware 1.7 identifies itself as the
        // headset even though requests on the cable are addressed locally.
        let wired = self.pid == 0x56e && sent[9] == 0 && wire[8..10] == [0x80, 0x80];
        ensure!(
            wire[..8] == [self.report_id(), 2, sent[2], 0, 0, 0, 4 + count, 0]
                && matches!(wire[8], 0 | 0x80)
                && (wire[9] == sent[9] || wired)
                && wire[10..13] == [sent[10], 1, count]
                && wire[63] == 0,
            "Unexpected headset response header for {:04X} command {:02X}",
            self.pid,
            sent[10]
        );
        // Some marked replies omit the report ID from the XOR. The
        // BlackShark V3 family always includes it.
        let sum = xor(&wire[..62]);
        ensure!(
            wire[62] == sum
                || wire[8] == 0x80
                    && matches!(
                        self.kind,
                        Kind::BilliePro | Kind::Billie | Kind::Bastet | Kind::Odessa
                    )
                    && wire[62] == sum ^ wire[0],
            "Invalid headset checksum"
        );
        Ok(())
    }

    fn decode(self, cmd: Request, sent: &Frame, wire: &Frame) -> Result<u16> {
        use Request::*;
        ensure!(
            wire[..3] == [self.report_id(), 2, sent[2]],
            "Unexpected headset report, status or transaction"
        );
        if cmd == ChromaMode || (cmd == ForceChroma && self.kind == Kind::BilliePro) {
            return lighting::class_reply(sent, wire);
        }
        if let Assign(s @ (Setting::Dial | Setting::Cycle)) = cmd {
            return decode_oled(s, sent, wire);
        }
        if let Display(field) = cmd {
            let count = validate_display(sent, wire, field.width(oled::RECEIVER))?;
            if sent[8] < 128 {
                return Ok(0);
            }
            field.decode(oled::RECEIVER, &wire[9..9 + count])?;
            return Ok(if count == 1 {
                u16::from(wire[9])
            } else {
                u16::from_be_bytes([wire[9], wire[10]])
            });
        }
        let data = if self.v4() {
            ensure!(wire[62] == xor(&wire[3..62]), "Invalid headset checksum");
            ensure!(
                wire[3..6] == [0, 0, 0] && wire[7..9] == sent[7..9] && wire[6] <= 53,
                "Invalid protocol 4.0 reply"
            );
            let data = &wire[9..9 + usize::from(wire[6])];
            if sent[8] < 128 {
                ensure!(
                    data.is_empty() || data == &sent[9..9 + usize::from(sent[6])],
                    "Unexpected audio acknowledgement"
                );
                return Ok(0);
            }
            match (cmd, data) {
                (Assign(s), [1, trigger, _]) if s.trigger() == Some(*trigger) => &data[2..],
                // Airoha reports [wireless, Bluetooth]. Earbuds prefix
                // both connection masks with the device type.
                (Connected, [n @ 0..=1, 0..=1]) if self.kind == Kind::Airoha => {
                    return Ok((*n).into());
                }
                (Connected | EarbudMask, [1, n @ 0..=3, 0..=3])
                    if matches!(self.kind, Kind::Earbuds | Kind::Kuromi) =>
                {
                    return Ok(if cmd == EarbudMask {
                        u16::from(*n)
                    } else {
                        u16::from(*n != 0)
                    });
                }
                // getBatteryLevel returns left and right percentages.
                // 0xff means unavailable. Neither byte is a selector.
                (EarbudLevels, [left, right])
                    if matches!(self.kind, Kind::Earbuds | Kind::Kuromi) =>
                {
                    ensure!(
                        data.iter().all(|&n| n <= 100 || n == 255),
                        "Invalid headset battery percentage"
                    );
                    return Ok(u16::from_be_bytes([*left, *right]));
                }
                (Battery | Charging, [0, _]) | (Dnd | Silence, [1, _]) => &data[1..],
                (Timeout, [hi, lo]) => {
                    let seconds = u16::from_be_bytes([*hi, *lo]);
                    ensure!(
                        power::valid_silence_timeout(self.pid, seconds),
                        "Unknown headset timeout"
                    );
                    return Ok(seconds);
                }
                // The original five audio flags contain no mic indication.
                (MicrophoneJack, [_, _, _, _, _]) => return Ok(2),
                (MicrophoneJack, [_, _, _, _, _, state @ 0..=1]) => return Ok((*state).into()),
                (Listening(_), [1, _]) => &data[1..],
                (Cancellation, [1, state, level]) if noise::valid(*state, *level) => {
                    return Ok(u16::from_be_bytes([*state, *level]));
                }
                (SideSwitch | SideLevel, [1, 3, _]) => &data[2..],
                (Prompt(i), [1, index, _]) if *index == i => &data[2..],
                (Brightness, [1, 0, _]) => &data[2..],
                (ForceChroma, [flag @ 0..=1]) => return Ok(u16::from(*flag)),
                _ => bail!("Invalid audio selector or length"),
            }
        } else if cmd == Cancellation {
            // The BlackShark V3 Pro PS receiver acknowledges SET with a
            // status, not the two-byte GET payload. Verify the mode and
            // retained level with the regular readback after a change.
            // https://github.com/cunningorb/windows-headset-control/blob/main/docs/device-research.md
            if self.pid == 0x101b && sent[10] == 0x92 && wire[12] == 1 {
                self.audio_reply(sent, wire, 1)?;
                ensure!(wire[13] == 0, "Headset rejected the command");
                return Ok(0);
            }
            self.audio_reply(sent, wire, 2)?;
            let [state, level] = [wire[13], wire[14]];
            ensure!(noise::valid(state, level), "Unexpected ANC reply");
            if sent[10] & 128 != 0 {
                ensure!(
                    wire[13..15] == sent[13..15],
                    "Unexpected ANC acknowledgement"
                );
                return Ok(0);
            }
            return Ok(u16::from_be_bytes([state, level]));
        } else if let Prompt(index) = cmd {
            let set = sent[10] & 128 != 0;
            self.audio_reply(sent, wire, if set { 1 } else { 2 })?;
            if set {
                ensure!(wire[13] == 0, "Headset rejected the command");
                return Ok(0);
            }
            ensure!(wire[13] == index, "Unexpected voice prompt index");
            &wire[14..15]
        } else if cmd == Connected && self.receiver && sent[10] == 0x20 && wire[12] == 2 {
            // protocolAudio can return a second status byte. Only the
            // first is the receiver link (AudioValkyrieDongle, chunk 2715).
            // https://github.com/cunningorb/windows-headset-control/blob/main/docs/device-research.md
            self.audio_reply(sent, wire, 2)?;
            ensure!(wire[14] <= 1, "Unexpected headset response");
            &wire[13..14]
        } else {
            self.audio_reply(sent, wire, 1)?;
            if sent[6] == 5 {
                if matches!(self.kind, Kind::BilliePro | Kind::Valkyrie | Kind::Odessa) {
                    ensure!(wire[13] == 0, "Headset rejected the command");
                }
                return Ok(0);
            }
            &wire[13..14]
        };
        let b = data[0];
        match cmd {
            Assign(s) if s.accepts(b.into()) => Ok(b.into()),
            Connected if self.pid == oled::RECEIVER && b <= 100 => Ok(1),
            Connected if self.pid == oled::RECEIVER && b == 0xff => Ok(0),
            Connected if b <= 1 => Ok(b.into()),
            Battery if b <= 100 => Ok(b.into()),
            Charging if self.kind == Kind::Airoha && matches!(b, 4 | 5) => Ok(b.into()),
            Charging | Dnd | Silence | SideSwitch | Prompt(_) | ChromaEnabled if b <= 1 => {
                Ok(b.into())
            }
            Listening(f) if f.decode(b).is_some() => Ok(b.into()),
            Balance if b <= 20 => Ok(b.into()),
            SideLevel if b <= 15 => Ok(b.into()),
            Brightness => Ok(b.into()),
            ChromaEffect if matches!(b, 0..=3 | 8 | 12) => Ok(b.into()),
            Indicator if b <= 2 => Ok(u16::from(b) + 1),
            Timeout if power::valid_silence_timeout(self.pid, u16::from(b) * 60) => {
                Ok(u16::from(b) * 60)
            }
            _ => bail!("Invalid headset setting or disconnected receiver"),
        }
    }
}

#[cfg(target_os = "macos")]
enum Device {
    Feature(crate::mac::Audio),
    Interrupt(crate::mac::Interrupt),
}
#[cfg(not(target_os = "macos"))]
type Device = hidapi::HidDevice;

// During OLED transfers the Kraken V4 Pro hub can also send unsolicited
// audio reports. Only discard known role-2 notifications. A role-1 report
// (even for the same command) can belong to another controller.
// Sebax95's RF status trace and RGBLizard's captures/F-knob.in.txt.
pub(in crate::catalog) fn dock_status(frame: &[u8]) -> bool {
    frame.len() == 64
        && frame[..6] == [2, 2, 96, 0, 0, 0]
        && matches!(
            frame[6..13],
            [6, 0, 128, 128, 0x20, 2, 2] // radio link
                | [5, 0, 0, 128, 0x21 | 0x55, 2, 1] // battery or microphone
                | [5, 0, 128, 128, 0x13 | 0x19, 2, 1] // EQ or sidetone knob
        )
}

impl Model {
    // Synapse product 1383, mw/6640, _getElectronTransferInResultGeneral:
    // match the transaction and inner opcode/direction before interpreting
    // the payload. A report can arrive between any OUT and its interrupt IN.
    // Only repeat reads, never the command. Decode still validates the full
    // matching reply, including negative status, length, target and checksum.
    fn interrupt_reply(
        self,
        sent: &Frame,
        mut read: impl FnMut(&mut Frame, i32) -> Result<usize>,
    ) -> Result<Frame> {
        let deadline = Instant::now() + Duration::from_millis(400);
        for _ in 0..32 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let mut wire = [0; 64];
            let n = read(&mut wire, left.as_millis().max(1) as i32)?;
            if n == 0 {
                break;
            }
            if wire[0] != sent[0] {
                continue;
            }
            ensure!(n == wire.len(), "Incomplete audio report");
            if wire[2] != sent[2] {
                continue;
            }
            if self.v4()
                || sent[7] == 23
                || self.pid == oled::RECEIVER && matches!(sent[7..9], [0, 4 | 0x84])
                || self.kind == Kind::BilliePro && matches!(sent[7..9], [15, 0x10 | 0x90])
            {
                if wire[7..9] != sent[7..9] {
                    continue;
                }
            } else if wire[10] != sent[10]
                || wire[11] == 2
                || sent[7..9] == [22, 95] && sent[10] == 0x8c && wire[12] != sent[11]
            {
                // protocolAudio uses 0 for requests, 1 for responses and
                // 2 for events, including events with the very same opcode.
                // Haptic dial changes can also look like a different 8c reply.
                continue;
            }
            return Ok(wire);
        }
        bail!("Unexpected headset input. Close other controllers and read again")
    }
}

// Billie T1 has one brightness register and a separate Chroma switch.
// Synapse turns the lamps off with C3 00, C1 01. C1 alone cannot wake
// them. This concerns the headset LEDs only, never the hub display.
// https://github.com/RGBLizard/razer-kraken-v4-pro-linux/blob/main/captures/D-lighting.cmds.txt
fn kraken_brightness(
    value: Option<u16>,
    mut exchange: impl FnMut(Request, Option<u16>) -> Result<u16>,
) -> Result<u16> {
    use Request::{Brightness, ChromaEnabled};
    let was_on = exchange(ChromaEnabled, None)?;
    let Some(raw) = value else {
        return if was_on == 0 {
            Ok(0)
        } else {
            exchange(Brightness, None)
        };
    };
    let old = exchange(Brightness, None)?;
    let on = u16::from(raw != 0);
    let level = raw.max(1);
    if was_on != on {
        let sent = exchange(ChromaEnabled, Some(on));
        if exchange(ChromaEnabled, None)? != on {
            sent?;
            bail!("Brightness was not confirmed");
        }
        let current = exchange(Brightness, None)?;
        ensure!(
            current == old || current == level,
            "Lighting changed during verification"
        );
        if current == level {
            return Ok(0);
        }
    }
    let sent = exchange(Brightness, Some(level));
    let current = exchange(Brightness, None)?;
    ensure!(
        exchange(ChromaEnabled, None)? == on,
        "Lighting changed during verification"
    );
    if current == level {
        return Ok(0);
    }
    // Revert only our own switch transition, never another controller's
    // level. Do not resend the original write on a lost acknowledgement.
    if was_on != on && current == old {
        let restore = exchange(ChromaEnabled, Some(was_on));
        if exchange(ChromaEnabled, None)? != was_on {
            restore?;
            bail!("Lighting changed during verification");
        }
    }
    sent?;
    bail!("Brightness was not confirmed")
}

struct Headset {
    model: Model,
    device: Device,
    seq: u8,
    reply: Option<[u8; 90]>,
}

pub(super) fn open(pid: u16, model: Model) -> Result<Box<dyn Transport>> {
    ensure!(pid == model.pid, "Wrong USB audio model");
    Ok(Box::new(Headset::open(model)?))
}

impl Headset {
    fn open(model: Model) -> Result<Self> {
        let pid = model.pid;
        #[cfg(not(target_os = "macos"))]
        let device = super::open_usb(pid, model.interface)?;
        #[cfg(target_os = "macos")]
        let device = if model.feature() {
            Device::Feature(crate::mac::Audio::open(pid, model.interface)?)
        } else {
            Device::Interrupt(crate::mac::Interrupt::open(pid, model.interface)?)
        };
        Ok(Self {
            model,
            device,
            seq: 0,
            reply: None,
        })
    }

    fn exchange(&mut self, cmd: Request, value: Option<u16>) -> Result<u16> {
        self.seq = self.seq % 31 + 1;
        let sent = self.model.frame(cmd, value, self.seq);
        let wire = self.transfer_checked(&sent, value.is_some())?;
        self.model.decode(cmd, &sent, &wire)
    }
    fn transfer(&self, sent: &Frame) -> Result<Frame> {
        self.transfer_checked(sent, false)
    }
    fn transfer_checked(&self, sent: &Frame, writing: bool) -> Result<Frame> {
        let mut wire = [0; 64];
        wire[0] = self.model.report_id();
        thread::sleep(Duration::from_millis(if self.model.feature() {
            50
        } else {
            10
        }));
        if writing {
            crate::catalog::scenes::require_management()?;
        }
        #[cfg(not(target_os = "macos"))]
        let n = if self.model.feature() {
            self.device.send_feature_report(sent)?;
            thread::sleep(Duration::from_millis(100));
            self.device.get_feature_report(&mut wire)?
        } else {
            ensure!(
                self.device.write(sent)? == sent.len(),
                "Incomplete audio output"
            );
            return self
                .model
                .interrupt_reply(sent, |buf, ms| Ok(self.device.read_timeout(buf, ms)?));
        };
        #[cfg(target_os = "macos")]
        let n = match &self.device {
            Device::Feature(d) => {
                d.send(sent)?;
                thread::sleep(Duration::from_millis(100));
                d.recv(&mut wire)?
            }
            Device::Interrupt(d) => {
                ensure!(d.write(sent)? == sent.len(), "Incomplete audio output");
                return self
                    .model
                    .interrupt_reply(sent, |buf, ms| d.read_timeout(buf, ms));
            }
        };
        ensure!(n == wire.len(), "Incomplete audio report");
        Ok(wire)
    }
}

impl Model {
    fn transact(
        self,
        p: &[u8; 90],
        mut exchange: impl FnMut(Request, Option<u16>) -> Result<u16>,
    ) -> Result<[u8; 90]> {
        let (cmd, value) = self.parse(p)?;
        // One canonical SET can require a radio check, a switch and
        // several separate level or recovery transfers. Never interrupt
        // an in-flight response or block a verification read.
        let mut exchange = |request, next: Option<u16>| {
            if next.is_some() {
                crate::catalog::scenes::require_management()?;
            }
            exchange(request, next)
        };
        // The OLED and dial belong to the USB hub, even while the headset
        // is cabled or off. Battery and charging are themselves direct
        // read-only queries. Never gate any of these on a separate probe.
        let independent = self.pid == oled::RECEIVER
            && matches!(
                cmd,
                Request::Display(_)
                    | Request::Assign(Setting::Dial | Setting::Cycle)
                    | Request::Battery
                    | Request::Charging
            );
        let earbuds = cmd == Request::EarbudLevels;
        if self.receiver && !independent && !earbuds {
            ensure!(
                exchange(Request::Connected, None)? == 1,
                "Headset not connected"
            );
        }
        let result = if earbuds {
            let active = exchange(Request::EarbudMask, None)?;
            ensure!((1..=3).contains(&active), "Headset not connected");
            let mut levels = exchange(Request::EarbudLevels, None)?.to_be_bytes();
            ensure!(
                exchange(Request::EarbudMask, None)? == active,
                "Receiver changed. Refresh the device."
            );
            // Reject cached values for an absent side. Do not combine
            // levels or use the independent Bluetooth connection mask.
            for (side, level) in levels.iter_mut().enumerate() {
                if active & (1 << side) == 0 {
                    *level = 255;
                }
            }
            ensure!(levels != [255; 2], "Battery temporarily unavailable");
            u16::from_be_bytes(levels)
        } else if self.kind == Kind::BilliePro && cmd == Request::Brightness {
            kraken_brightness(value, exchange)?
        } else {
            exchange(cmd, value)?
        };
        let mut reply = *p;
        reply[0] = 2;
        if value.is_none() {
            if cmd == Request::MicrophoneJack {
                reply[5] = 1;
                reply[8] = result as u8;
            } else if cmd == Request::Cancellation {
                reply[5] = 3;
                reply[9..11].copy_from_slice(&result.to_be_bytes());
            } else if matches!(
                cmd,
                Request::SideLevel | Request::SideSwitch | Request::Prompt(_)
            ) {
                reply[5] = 3;
                reply[10] = result as u8;
            } else if let Request::Assign(s) = cmd {
                ensure!(s.accepts(result), "Unexpected headset function");
                reply[9..11].copy_from_slice(&result.to_be_bytes());
            } else if earbuds
                || cmd == Request::Timeout
                || matches!(cmd, Request::Display(_)) && p[5] == 2
            {
                reply[8..10].copy_from_slice(&result.to_be_bytes());
            } else {
                reply[7 + usize::from(p[5])] = result as u8;
            }
        } else {
            reply[5] = 0;
            reply[8..88].fill(0);
        }
        reply[88] = xor(&reply[2..88]);
        Ok(reply)
    }
}

fn firmware_reply(p: &[u8; 90], version: &[u8]) -> Result<[u8; 90]> {
    ensure!(
        version.len() == 4 && version != [0; 4] && version != [0xff; 4],
        "Missing local firmware version"
    );
    let mut reply = *p;
    reply[0] = 2;
    reply[8..12].copy_from_slice(version);
    reply[88] = xor(&reply[2..88]);
    Ok(reply)
}

impl Model {
    pub(super) fn receiver_listing(self) -> bool {
        self.kind == Kind::Earbuds
    }

    // For these rzDevice40 products, productId and dongleId coincide.
    // Both GETs address DockDongle (7), never AudioHeadsetSpeakerMic (3).
    fn earbud_firmware(
        self,
        p: &[u8; 90],
        seq: &mut u8,
        mut transfer: impl FnMut(&Frame) -> Result<Frame>,
    ) -> Result<[u8; 90]> {
        ensure!(
            self.receiver_listing()
                && p[..8] == [0, 31, 0, 0, 0, 4, 0, 0x93]
                && p[8..88].iter().all(|&b| b == 0)
                && p[88..] == [4 ^ 0x93, 0],
            "Invalid receiver firmware query"
        );
        let mut get = |length, op| -> Result<Frame> {
            *seq = *seq % 31 + 1;
            let mut sent = [0; 64];
            sent[0] = self.report_id();
            sent[2] = 0xe0 | *seq;
            sent[6] = length;
            sent[8] = op;
            sent[62] = xor(&sent[3..62]);
            let wire = transfer(&sent)?;
            ensure!(
                wire[0] == sent[0]
                    && wire[2..6] == sent[2..6]
                    && wire[7..9] == sent[7..9]
                    && matches!(wire[6], 0 | 4)
                    && wire[62] == xor(&wire[3..62]),
                "Invalid receiver firmware reply"
            );
            Ok(wire)
        };
        let mut wire = get(4, 0x93)?;
        // Only a verified unsupported-command status permits the alternate
        // GET. Its request is empty even though the reply has four bytes.
        if wire[1] == 5 {
            wire = get(0, 0x87)?;
        }
        ensure!(
            wire[1] == 2 && wire[6] == 4,
            "Receiver firmware unavailable"
        );
        firmware_reply(p, &wire[9..13])
    }

    // Synapse AudioBillieT1, AudioBillieT2 and AudioValkyrie read the
    // local endpoint. Never label a receiver version as a headset version.
    pub(super) fn firmware_command(self) -> Option<u8> {
        matches!(self.kind, Kind::BilliePro | Kind::Billie | Kind::Valkyrie)
            .then_some(if self.receiver { 0x93 } else { 0x87 })
    }

    fn local_firmware(
        self,
        p: &[u8; 90],
        transfer: impl FnOnce(&Frame) -> Result<Frame>,
    ) -> Result<[u8; 90]> {
        let op = self
            .firmware_command()
            .context("No local firmware command")?;
        ensure!(
            p[..8] == [0, 31, 0, 0, 0, 4, 0, op]
                && p[8..88].iter().all(|&b| b == 0)
                && p[88..] == [4 ^ op, 0],
            "Invalid local firmware query"
        );
        // protocolAudio GET [2, 0, 0], with the radio forwarding bit clear.
        let mut sent = [0; 64];
        sent[0] = self.report_id();
        sent[2] = 96;
        sent[6] = 4;
        sent[10] = 2;
        sent[62] = xor(&sent[..62]);
        let wire = transfer(&sent)?;
        self.audio_reply(&sent, &wire, 24)?;
        if self.kind == Kind::Billie {
            // Product 1387, chunks 7930/9656 and 555. USB 056B and
            // local receiver 056C both return the first four bytes.
            // Never switch modes or fall back to a forwarded version.
            return firmware_reply(p, &wire[13..17]);
        }
        // Synapse findMaxVersion compares each component's four numeric
        // parts in order. Never substitute a default for an empty list.
        let version = wire[13..37].chunks_exact(4).max().unwrap();
        firmware_reply(p, version)
    }

    fn eq_inner(self, p: &[u8; 90]) -> Result<(u8, Vec<u8>, usize)> {
        if bands::order::supports(self.pid) && matches!(p[7] & 127, 21 | 30 | 96 | 97 | 107) {
            bands::order::inner(self.pid, p)
        } else if bands::mic::supports(self.pid) && matches!(p[7] & 127, 22 | 23) {
            bands::mic::inner(self.pid, p)
        } else {
            bands::Op::packet(self.pid, p)?.command(self.pid)
        }
    }
    fn validate_eq_v4(self, p: &[u8; 90]) -> Result<()> {
        if bands::mic::airoha(self.pid) && p[9] == 2 {
            bands::mic::validate_v4(self.pid, p)
        } else {
            bands::v4::validate(self.pid, p)
        }
    }
    fn eq_frame(self, p: &[u8; 90], seq: u8) -> Result<Frame> {
        if self.v4() {
            self.validate_eq_v4(p)?;
            let mut sent = [0; 64];
            sent[0] = self.report_id();
            sent[2] = match self.kind {
                Kind::Chroma => seq,
                Kind::Airoha => 96,
                _ => 96 | seq,
            };
            let n = usize::from(p[5]);
            sent[6..9 + n].copy_from_slice(&p[5..8 + n]);
            sent[62] = xor(&sent[3..62]);
            return Ok(sent);
        }
        let (op, mut payload, _) = self.eq_inner(p)?;
        // Both BlackShark V2 HyperSpeed connections store wire gain minus
        // five. Bias only this speaker write, never reads or microphone EQ.
        // https://github.com/openrazer/openrazer/pull/2862#issuecomment-5039183724
        if self.kind == Kind::Odessa && op == 0x95 {
            for gain in &mut payload {
                *gain = (*gain as i8 + 5) as u8;
            }
        }
        let mut sent = [0u8; 64];
        sent[0] = self.report_id();
        sent[2] = if self.kind == Kind::Odessa {
            96 | seq
        } else {
            96
        };
        sent[6] = 4 + payload.len() as u8;
        sent[9] = if self.receiver { 128 } else { 0 };
        sent[10] = op;
        sent[12] = payload.len() as u8;
        sent[13..13 + payload.len()].copy_from_slice(&payload);
        sent[62] = xor(&sent[..62]);
        Ok(sent)
    }

    fn eq_reply(self, p: &[u8; 90], sent: &Frame, wire: &Frame) -> Result<[u8; 90]> {
        if self.v4() {
            self.validate_eq_v4(p)?;
            ensure!(
                wire[..6] == [self.report_id(), 2, sent[2], 0, 0, 0]
                    && wire[7..9] == sent[7..9]
                    && wire[6] <= 53
                    && wire[62] == xor(&wire[3..62]),
                "Invalid equalizer response"
            );
            let n = usize::from(wire[6]);
            let data = &wire[9..9 + n];
            ensure!(
                if p[7] < 128 {
                    data.is_empty() || data == &sent[9..9 + usize::from(sent[6])]
                } else {
                    match p[7] {
                        128 => n == 4,
                        129 => n == if self.pid == 0x5b9 { 14 } else { 12 },
                        _ => false,
                    }
                },
                "Unexpected equalizer acknowledgement"
            );
            let mut reply = *p;
            reply[0] = 2;
            reply[5] = wire[6];
            reply[8..88].fill(0);
            reply[8..8 + n].copy_from_slice(data);
            reply[88] = xor(&reply[2..88]);
            return Ok(reply);
        }
        let (op, _, size) = self.eq_inner(p)?;
        ensure!(op == sent[10], "Unexpected headset EQ header");
        self.audio_reply(sent, wire, size as u8)?;
        let mut reply = *p;
        reply[0] = 2;
        reply[8..88].fill(0);
        reply[5] = if p[7] >= 128 {
            reply[8..8 + size].copy_from_slice(&wire[13..13 + size]);
            size as u8
        } else {
            if matches!(self.kind, Kind::BilliePro | Kind::Valkyrie | Kind::Odessa) {
                ensure!(wire[13] == 0, "Headset rejected the command");
            }
            0
        };
        reply[88] = xor(&reply[2..88]);
        Ok(reply)
    }
}

impl Transport for Headset {
    fn send(&mut self, p: &[u8; 90]) -> Result<()> {
        ensure!(self.reply.is_none(), "Pending audio response");
        if crate::catalog::scenes::wired::allowed(self.model.pid, p) {
            return self.wired_lighting(p);
        }
        if p[6..8] == [15, 3] {
            return self.send_row(p);
        }
        if matches!(p[6..8], [0, 0x87 | 0x93]) {
            self.reply = Some(if self.model.receiver_listing() {
                let mut seq = self.seq;
                let result = self
                    .model
                    .earbud_firmware(p, &mut seq, |sent| self.transfer(sent));
                self.seq = seq;
                result?
            } else {
                self.model.local_firmware(p, |sent| self.transfer(sent))?
            });
            return Ok(());
        }
        if p[6] == 22 {
            self.seq = self.seq % 31 + 1;
            let sent = self.model.haptic_frame(p, self.seq)?;
            if self.model.receiver {
                ensure!(
                    self.exchange(Request::Connected, None)? == 1,
                    "Headset not connected"
                );
            }
            let wire = self.transfer(&sent)?;
            self.reply = Some(self.model.haptic_reply(p, &sent, &wire)?);
            return Ok(());
        }
        if p[6] == 24
            && (bands::modern(self.model.pid)
                && matches!((p[7] & 127, p[5]), (19 | 30, 1) | (21, 10))
                || bands::mic::supports(self.model.pid)
                    && !self.model.v4()
                    && matches!(p[7] & 127, 22 | 23)
                || bands::v4::supports(self.model.pid) && (p[7] & 127) <= 1
                || self.model.kind == Kind::Valkyrie
                    && matches!(p[7] & 127, 21..=23 | 30 | 96 | 97 | 107))
        {
            if self.model.v4() {
                self.model.validate_eq_v4(p)?;
            } else {
                self.model.eq_inner(p)?;
            }
            if self.model.receiver {
                ensure!(
                    self.exchange(Request::Connected, None)? == 1,
                    "Headset not connected"
                );
            }
            self.seq = self.seq % 31 + 1;
            let sent = self.model.eq_frame(p, self.seq)?;
            let wire = self.transfer(&sent)?;
            self.reply = Some(self.model.eq_reply(p, &sent, &wire)?);
            return Ok(());
        }
        self.reply = Some(
            self.model
                .transact(p, |cmd, value| self.exchange(cmd, value))?,
        );
        Ok(())
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        self.reply.take().context("No pending audio response")
    }
}
