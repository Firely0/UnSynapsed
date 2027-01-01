//! Two TCP dialects share one clock/identification exchange. Aether uses
//! variable 2.5 reports. The older bridge wraps fixed reports in WLED and
//! handles Wi-Fi setup on a separate set of one-byte commands.
use super::*;
use std::io::{Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dialect {
    Variable,
    Bridge,
}
pub(super) struct Session<T> {
    channel: T,
    dialect: Dialect,
    broken: bool,
    pub(super) owner: Option<[u8; 6]>,
    pub(super) verified: Option<Light>,
}

fn clock() -> Result<[u8; 9]> {
    let fields = crate::daytime::local()?;
    let [y, m, d, h, n, s, ms] = fields;
    Ok([y / 100, y % 100, m, d, h, n, s, ms / 100, ms % 100]
        .map(|x| ((x / 10) * 16 + x % 10) as u8))
}

fn checksum(frame: &[u8]) -> u8 {
    frame[2..frame.len() - 2].iter().fold(0, |sum, b| sum ^ b)
}

fn report(class: u8, op: u8, payload: &[u8], fixed: bool) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        payload.len() <= if fixed { 80 } else { 255 },
        "Lighting command too long"
    );
    let size = if fixed { 90 } else { 10 + payload.len() };
    let mut f = Zeroizing::new(vec![0; size]);
    if !fixed {
        f[2..4].copy_from_slice(&(size as u16).to_be_bytes());
    }
    f[5] = payload.len() as u8;
    f[6] = class;
    f[7] = op;
    f[8..8 + payload.len()].copy_from_slice(payload);
    f[size - 2] = checksum(&f);
    Ok(f)
}

fn read_frame(io: &mut impl Read) -> Result<Vec<u8>> {
    let mut h = [0; 4];
    io.read_exact(&mut h)?;
    let n = u16::from_be_bytes([h[2], h[3]]) as usize;
    ensure!((5..=4106).contains(&n), "Invalid lighting response length");
    let mut f = vec![0; n];
    f[..4].copy_from_slice(&h);
    io.read_exact(&mut f[4..])?;
    Ok(f)
}
fn decode(f: &[u8], class: u8, op: u8, fixed: bool) -> Result<Vec<u8>> {
    ensure!(
        f.len() >= 10 && f[0] == 2 && f[1] == 0,
        "Lighting request was rejected"
    );
    ensure!(f[6..8] == [class, op], "Unexpected lighting response");
    ensure!(checksum(f) == f[f.len() - 2], "Lighting checksum mismatch");
    let len = if fixed {
        ensure!(f.len() == 90 && f[5] <= 80, "Invalid bridge response");
        usize::from(f[5])
    } else {
        // In the variable FW25 dialect the outer length (bytes 2–3)
        // includes both header and footer. Razer IoT SDK 2.0.10 uses
        // that length minus 10, even when the byte at offset 5 differs.
        f.len() - 10
    };
    Ok(f[8..8 + len].to_vec())
}

impl<T: Read + Write> Session<T> {
    pub(super) fn interrupted(&self) -> bool {
        self.broken
    }
    pub(super) fn check_connection(&self) -> Result<()> {
        ensure!(
            !self.broken,
            "Connection interrupted. Read the device again."
        );
        Ok(())
    }
    pub(super) fn is_aether(&self) -> bool {
        self.dialect == Dialect::Variable
    }
    pub(super) fn start(mut channel: T) -> Result<Self> {
        let mut hello = report(0x12, 2, &clock()?, false)?;
        hello[0] = 0xaa;
        hello[4] = 2;
        hello[17] ^= 2;
        channel.write_all(&hello)?;
        let f = read_frame(&mut channel)?;
        let dialect = match f[..2] {
            [2, 0] => {
                decode(&f, 0x12, 2, false)?;
                Dialect::Variable
            }
            [0xaa, 2] if f[4] == 2 => Dialect::Bridge,
            _ => anyhow::bail!("Unrecognized lighting protocol"),
        };
        Ok(Self {
            channel,
            dialect,
            broken: false,
            owner: None,
            verified: None,
        })
    }
    pub(super) fn command(&mut self, class: u8, op: u8, payload: &[u8]) -> Result<Vec<u8>> {
        let bridge = self.dialect == Dialect::Bridge;
        let net = bridge && class == 0x12;
        let mut request = Zeroizing::new(Vec::new());
        if net {
            let len = u16::try_from(5 + payload.len())?;
            request.reserve(usize::from(len));
            request.extend_from_slice(&[0xaa, 0]);
            request.extend_from_slice(&len.to_be_bytes());
            request.push(op);
            request.extend_from_slice(payload);
        } else {
            if bridge {
                request.extend_from_slice(&[0xaa, 0, 0, 95, 0]);
            }
            request.extend_from_slice(&report(class, op, payload, bridge)?);
        }
        self.check_connection()?;
        self.broken = true;
        self.channel.write_all(&request)?;
        drop(request);
        // A device may emit status 0x0A between a command and its reply.
        // A short/unframed response poisons the connection. Never retry writes.
        for _ in 0..8 {
            let f = read_frame(&mut self.channel)?;
            if bridge {
                ensure!(f[0] == 0xaa && f.len() <= 1028, "Invalid bridge frame");
                if f[1] == 10 {
                    continue;
                }
                if net {
                    ensure!(f[4] == op, "Mismatched bridge reply");
                    self.broken = false;
                    ensure!(f[1] == 2, "Bridge command rejected");
                    return Ok(f[5..].to_vec());
                }
                ensure!(
                    matches!(f[1], 0 | 2) && f[4] == 0 && f.len() == 95,
                    "Invalid wrapped report"
                );
            }
            let inner = if bridge { &f[5..] } else { &f[..] };
            ensure!(
                inner.len() >= 10 && checksum(inner) == inner[inner.len() - 2],
                "Invalid lighting checksum or length"
            );
            if inner[0] == 10 {
                continue;
            }
            ensure!(
                inner[1] == 0 && inner[6..8] == [class, op],
                "Unrelated lighting response"
            );
            self.broken = false;
            return decode(inner, class, op, bridge);
        }
        anyhow::bail!("No matching light response. Read the device again.")
    }
    pub(super) fn identity(&mut self, ip: Ipv4Addr) -> Result<Light> {
        let data = self.command(0x12, 0x8d, &[])?;
        ensure!(data.len() >= 2, "Missing product number");
        let pid = u16::from_be_bytes([data[0], data[1]]);
        ensure!(
            room_lights::supported(pid),
            "Unsupported Wi-Fi light {pid:04X}"
        );
        let data = self.command(0x12, 0x89, &[])?;
        let mac = data
            .try_into()
            .map_err(|_| anyhow::anyhow!("Missing hardware address"))?;
        let light = Light { ip, pid, mac };
        ensure!(light.valid(), "Invalid light identity");
        Ok(light)
    }
    pub(super) fn identify(&mut self) -> Result<()> {
        self.command(0x12, 0x0c, &[])?;
        Ok(())
    }
    pub(super) fn join(&mut self, ssid: &str, password: &str) -> Result<()> {
        ensure!(
            (1..=32).contains(&ssid.len()) && !ssid.contains('\0'),
            "Enter a Wi-Fi name of 1 to 32 bytes"
        );
        ensure!(
            (8..=63).contains(&password.len()) && !password.contains('\0'),
            "Enter an 8 to 63 byte Wi-Fi passphrase"
        );
        let mut data = Zeroizing::new(Vec::with_capacity(2 + ssid.len() + password.len()));
        data.push(ssid.len() as u8);
        data.push(password.len() as u8);
        data.extend_from_slice(ssid.as_bytes());
        data.extend_from_slice(password.as_bytes());
        let r = self
            .command(0x12, 5, &data)
            .context("Setup interrupted. Check the light on your home network before retrying")?;
        ensure!(r.len() == 2, "Missing Wi-Fi confirmation");
        ensure!(
            r[0] == 1,
            "Wi-Fi configuration rejected (device code {})",
            r[1]
        );
        Ok(())
    }
}

// Aether Chroma Frame V2. Bytes 2–3 carry the full wire length. Byte 5 is
// the low payload byte even for a chain longer than 83 LEDs. Outgoing
// TCP control commands still have the 255-byte payload limit in report().
pub(super) fn frame_v2(region: u8, rows: u8, cols: u8, rgb: &[[u8; 3]]) -> Result<Vec<u8>> {
    ensure!(
        rows > 0
            && cols > 0
            && rgb.len() == usize::from(rows) * usize::from(cols)
            && rgb.len() <= usize::from(strip::LIMIT),
        "Invalid LED matrix dimensions"
    );
    let len = 16 + 3 * rgb.len();
    let mut frame = vec![0; len];
    frame[2..4].copy_from_slice(&(len as u16).to_be_bytes());
    frame[5..14].copy_from_slice(&[
        (len - 10) as u8,
        0x0f,
        7,
        region,
        132,
        0,
        rows - 1,
        0,
        cols - 1,
    ]);
    frame[14..len - 2].copy_from_slice(rgb.as_flattened());
    frame[len - 2] = checksum(&frame);
    Ok(frame)
}

impl Session<TcpStream> {
    pub(super) fn tcp(&self) -> &TcpStream {
        &self.channel
    }
}
