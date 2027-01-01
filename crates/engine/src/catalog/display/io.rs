use super::*;

pub(super) trait Bus {
    fn get(&mut self, code: u8) -> Result<u8>;
    fn set(&mut self, code: u8, value: u8) -> Result<()>;
    fn hdr_active(&self) -> bool {
        false
    }
}

const MODE: [u8; 6] = [11, 12, 14, 13, 15, 16];
const GAMMA: [u8; 3] = [8, 4, 0];
const GAMUT: [u8; 3] = [2, 3, 4];
const COLOR: [u8; 6] = [5, 12, 4, 8, 1, 11];
const SOURCE: [u8; 4] = [0, 17, 15, 19];

fn index(raw: u8, choices: &[u8]) -> Result<u8> {
    choices
        .iter()
        .position(|v| *v == raw)
        .map(|i| i as u8)
        .context("Unrecognized monitor setting")
}
fn source(raw: u8) -> Result<u8> {
    let n = index(raw, &SOURCE)?;
    ensure!(n != 0, "No active source");
    Ok(n)
}
fn toggle(raw: u8) -> Result<bool> {
    Ok(index(raw, &[0, 1])? != 0)
}

pub(super) fn read(io: &mut dyn Bus, pid: u16, field: Field) -> Result<Panel> {
    read_with(pid, field, |code| io.get(code))
}

fn read_with(pid: u16, field: Field, mut get: impl FnMut(u8) -> Result<u8>) -> Result<Panel> {
    let v = match field {
        Game => {
            let n = index(get(0xdc)?, &MODE)?;
            let mut g = Gaming::preset(pid, n);
            if n == 5 {
                g.brightness = get(0x10)?;
                g.contrast = get(0x12)?;
                g.overdrive = get(0xeb)?;
                g.gamma = index(get(0x72)?, &GAMMA)?;
                if pid == FAST {
                    g.gamut = index(get(0x5f)?, &GAMUT)?;
                }
            }
            Panel::Gaming(g)
        }
        Temperature => {
            let preset = index(get(0x14)?, &COLOR)?;
            let gain = if preset == 5 {
                [get(0x16)?, get(0x18)?, get(0x1a)?]
            } else {
                [50; 3]
            };
            Panel::Color { preset, gain }
        }
        Input => Panel::Input(if toggle(get(0xea)?)? {
            0
        } else {
            source(get(0x60)?)?
        }),
        Counter => Panel::Counter(get(0xee)?),
        Hdr => Panel::Enabled(toggle(get(0xec)?)?),
        Adaptive => Panel::Enabled(toggle(get(0xe9)?)?),
        Cinema => Panel::Enabled(index(get(0xdd)?, &[0, 2])? != 0),
        Multi => {
            let mode = get(0x7d)?;
            let input = if mode == 0 {
                if source(get(0x60)?)? == 2 { 1 } else { 2 }
            } else {
                source(get(0x7e)?)?
            };
            let (size, position) = if mode == 1 {
                (index(get(0x80)?, &[1, 2, 3])?, get(0x81)?)
            } else {
                (0, 3)
            };
            Panel::Dual {
                mode,
                input,
                size,
                position,
            }
        }
    };
    ensure!(
        field.accepts(pid, v),
        "Unsupported value for {}",
        field.group()
    );
    Ok(v)
}

fn allowed(io: &mut dyn Bus, pid: u16, f: Field, next: Panel) -> Result<()> {
    if matches!(f, Game | Temperature | Multi | Cinema) && io.hdr_active() {
        ensure!(
            !toggle(io.get(0xec)?)?,
            "Turn off HDR before changing {}",
            f.group()
        );
    }
    if matches!(f, Adaptive | Hdr) && next == Panel::Enabled(true) {
        ensure!(io.get(0x7d)? == 0, "Turn off PiP or PBP first");
    }
    if pid == FAST {
        if matches!(f, Game | Temperature) {
            ensure!(io.get(0xdd)? == 0, "Turn off THX Cinema first");
        }
        if f == Temperature && index(io.get(0xdc)?, &MODE)? == 5 {
            ensure!(io.get(0x5f)? == GAMUT[0], "Select Native color gamut first");
        }
        if f == Cinema && next == Panel::Enabled(true) {
            ensure!(
                index(io.get(0x14)?, &COLOR)? != 4,
                "Choose a different color temperature before turning on THX Cinema"
            );
        }
    }
    if let Panel::Dual {
        mode: 1 | 2, input, ..
    } = next
    {
        ensure!(
            source(io.get(0x60)?)? != input,
            "Select a different input for the second picture"
        );
    }
    if let Panel::Input(n) = next
        && n > 0
        && index(io.get(0x7d)?, &[0, 1, 2])? != 0
    {
        ensure!(
            source(io.get(0x7e)?)? != n,
            "This input is in use by the second picture"
        );
    }
    Ok(())
}

// Undo a partial preset only while each field still has the value we set.
// Do not flip a display back to another input after losing the DDC link.
struct Edits<'a> {
    io: &'a mut dyn Bus,
    reviewed: [Option<u8>; 256],
    done: Vec<(u8, u8, u8)>,
    selector: Option<(u8, u8)>,
    switched: bool,
}
impl Edits<'_> {
    fn review(&mut self, pid: u16, field: Field) -> Result<Panel> {
        self.reviewed.fill(None);
        read_with(pid, field, |code| {
            let value = self.io.get(code)?;
            self.reviewed[code as usize] = Some(value);
            Ok(value)
        })
    }

    fn select(&mut self, pid: u16, field: Field, code: u8, value: u8) -> Result<()> {
        self.change(code, value)?;
        self.selector = Some((code, value));
        if self.reviewed[code as usize] != Some(value) {
            // A new bank can expose previously hidden fields. Validate the
            // complete backup before writing any of them or using it for undo.
            self.review(pid, field)?;
            ensure!(
                self.reviewed[code as usize] == Some(value),
                "Monitor settings changed. Refresh this page."
            );
        }
        Ok(())
    }
    fn check_selector(&mut self, code: u8) -> Result<()> {
        if let Some((selector, expected)) = self.selector
            && code != selector
        {
            ensure!(
                self.io.get(selector)? == expected,
                "Monitor settings changed. Refresh this page."
            );
        }
        Ok(())
    }
    fn change(&mut self, code: u8, value: u8) -> Result<()> {
        let old = self.io.get(code)?;
        ensure!(
            self.reviewed[code as usize].is_none_or(|previous| previous == old),
            "Monitor settings changed. Refresh this page."
        );
        if value == old {
            return Ok(());
        }
        self.check_selector(code)?;
        if code == 0x60 {
            self.switched = true;
        }
        self.done.push((code, old, value));
        self.io.set(code, value)?;
        ensure!(
            self.io.get(code)? == value,
            "Monitor did not confirm {code:02X}"
        );
        Ok(())
    }
    fn apply(&mut self, pid: u16, f: Field, v: Panel) -> Result<()> {
        match v {
            Panel::Gaming(g) => {
                self.select(pid, f, 0xdc, MODE[g.preset as usize])?;
                if g.preset == 5 {
                    self.change(0x10, g.brightness)?;
                    self.change(0x12, g.contrast)?;
                    self.change(0xeb, g.overdrive)?;
                    self.change(0x72, GAMMA[g.gamma as usize])?;
                    if pid == FAST {
                        self.change(0x5f, GAMUT[g.gamut as usize])?;
                    }
                }
            }
            Panel::Color { preset, gain } => {
                self.select(pid, f, 0x14, COLOR[preset as usize])?;
                if preset == 5 {
                    for (code, n) in [0x16, 0x18, 0x1a].into_iter().zip(gain) {
                        self.change(code, n)?;
                    }
                }
            }
            Panel::Counter(n) => self.change(0xee, n)?,
            Panel::Enabled(v) => match f {
                Hdr => self.change(0xec, u8::from(v))?,
                Adaptive => self.change(0xe9, u8::from(v))?,
                Cinema => self.change(0xdd, if v { 2 } else { 0 })?,
                _ => bail!("Unknown monitor switch"),
            },
            Panel::Input(n) => {
                self.select(pid, f, 0xea, u8::from(n == 0))?;
                if n != 0 {
                    self.change(0x60, SOURCE[n as usize])?;
                }
            }
            Panel::Dual {
                mode,
                input,
                size,
                position,
            } => {
                self.select(pid, f, 0x7d, mode)?;
                if mode != 0 {
                    self.change(0x7e, SOURCE[input as usize])?;
                }
                if mode == 1 {
                    self.change(0x80, size + 1)?;
                    self.change(0x81, position)?;
                }
            }
        }
        ensure!(!self.done.is_empty(), "No display setting changed");
        let now = read(self.io, pid, f)?;
        ensure!(
            matches!(v, Panel::Dual { mode: 0, .. }) && matches!(now, Panel::Dual { mode: 0, .. })
                || v == now,
            "Monitor changed during confirmation"
        );
        Ok(())
    }
    fn restore(mut self) -> Result<()> {
        if self.switched {
            bail!("The monitor may be on another input. Check it using the monitor buttons.");
        }
        let mut partial = false;
        while let Some((code, old, new)) = self.done.pop() {
            let current = self.io.get(code).ok();
            if current == Some(old) {
                continue;
            }
            if current != Some(new)
                || self.check_selector(code).is_err()
                || self.io.set(code, old).is_err()
                || self.io.get(code).ok() != Some(old)
            {
                partial = true;
                // Further reversions can affect another mode if we lose contact.
                break;
            }
        }
        ensure!(
            !partial,
            "Some display settings could not be restored. Check the monitor."
        );
        Ok(())
    }
}
pub(super) fn write(
    io: &mut dyn Bus,
    pid: u16,
    field: Field,
    previous: Panel,
    next: Panel,
) -> Result<()> {
    ensure!(
        supported(pid)
            && field.accepts(pid, next)
            && field.accepts(pid, previous)
            && next != previous,
        "Invalid display setting"
    );
    allowed(io, pid, field, next)?;
    // Capture the raw values checked by the review. The rollback read of
    // each register must not quietly adopt a later change as its baseline.
    let mut txn = Edits {
        io,
        reviewed: [None; 256],
        done: Vec::new(),
        selector: None,
        switched: false,
    };
    ensure!(
        txn.review(pid, field)? == previous,
        "Monitor settings changed. Refresh this page."
    );
    if let Err(e) = txn.apply(pid, field, next) {
        if let Err(r) = txn.restore() {
            bail!("{e:#}. {r:#}");
        }
        return Err(e);
    }
    Ok(())
}

pub(super) fn checked(code: u8, now: u32, maximum: u32) -> Result<u8> {
    if matches!(code, 0x10 | 0x12 | 0x16 | 0x18 | 0x1a) {
        ensure!(
            maximum == 100 && now <= maximum,
            "Unexpected monitor range for {code:02X}"
        );
    }
    Ok(u8::try_from(now)?)
}
