//! Use only the same volatile RGB and mode registers already used by
//! the editor. In particular, the fourth byte is observed, never sent.
use super::*;

pub(in crate::catalog::kraken) fn open_selected(unit: Unit) -> Result<Box<dyn Reports>> {
    #[cfg(test)]
    if crate::TEST_SUPPORT {
        return super::tests::opener()(unit);
    }
    let pid = unit.pid;
    ensure!(
        !crate::TEST_SUPPORT
            && game_candidate(pid)
            && !unit.bluetooth
            && units::selected() == Some(unit)
            && scenes::same_arrival(pid, Some(unit))
            && units::unique_usb(pid)? == unit,
        TARGET
    );
    scenes::require_device_management(pid)?;
    #[cfg(target_os = "macos")]
    let device = crate::mac::Headset::open(pid, 3)?;
    #[cfg(not(target_os = "macos"))]
    let device = {
        let io = crate::catalog::audio::open_usb(pid, 3)?;
        let info = io.get_device_info()?;
        ensure!(
            info.vendor_id() == 0x1532
                && info.product_id() == pid
                && info.interface_number() == 3
                && matches!(info.bus_type(), hidapi::BusType::Usb)
                && units::hid(&info),
            CHANGED
        );
        io
    };
    Ok(Box::new(device))
}

pub(super) enum Target {
    Inspect,
    Dark,
    Color([u8; 3]),
    Restore,
}

#[derive(Clone, Copy)]
pub(super) struct Receipt {
    unit: Unit,
    saved: State,
    last: State,
    // A stop can interrupt between the RGB transfer and mode reselect.
    // Even when the register already equals the original, latch it again.
    pending_mode: bool,
}

impl Receipt {
    pub(super) fn changed(self) -> bool {
        self.pending_mode || self.last != self.saved
    }

    pub(super) fn overlay(self, session: &mut Session, rows: &mut Readings) {
        let Some(Reading::Lighting(state)) = session.initial else {
            return;
        };
        if session.unit == Some(self.unit)
            && self.last == state
            && let Some(layout) = layout(session.pid)
            && let (Ok(actual), Ok(saved)) = (layout.value(state), layout.value(self.saved))
            && let Some((_, Ok(value))) = rows
                .iter_mut()
                .find(|(c, _)| *c == Control::Kraken { rgb: true })
            && *value == actual
        {
            session.initial = Some(Reading::Lighting(self.saved));
            *value = saved;
        }
    }
}

fn write_ram(
    io: &mut dyn Reports,
    receipt: &mut Receipt,
    expected: State,
    stop: &AtomicBool,
    mode: bool,
) -> Result<bool> {
    let unit = receipt.unit;
    let layout = layout(unit.pid).context(TARGET)?;
    let request = if mode {
        write_request(layout.mode, &[expected.mode])
    } else {
        write_request(layout.rgb.context(TARGET)?, &expected.colour[..3])
    };
    idle(io)?;
    ensure!(
        units::selected() == Some(unit) && scenes::same_arrival(unit.pid, Some(unit)),
        CHANGED
    );
    scenes::require_device_management(unit.pid)?;
    if stop.load(Ordering::Acquire) {
        return Ok(false);
    }
    let sent = io.output(&request);
    let actual = layout
        .snapshot(io)
        .context("Could not verify the game colors. Check headset lighting.")?;
    // A missing reply is conclusive only if this SET changed an observed
    // byte. Never infer a successful same-mode reselect or retry a SET.
    if actual != expected || actual == receipt.last {
        sent?;
        ensure!(
            actual == expected,
            "The headset did not confirm the game colors"
        );
    }
    receipt.last = actual;
    receipt.pending_mode = !mode;
    Ok(true)
}

pub(super) fn update(
    io: &mut dyn Reports,
    unit: Unit,
    previous: Option<Receipt>,
    target: Target,
    stop: &AtomicBool,
) -> Result<Option<Receipt>> {
    ensure!(
        game_candidate(unit.pid)
            && !unit.bluetooth
            && units::selected() == Some(unit)
            && scenes::same_arrival(unit.pid, Some(unit))
            && previous.is_none_or(|p| p.unit == unit),
        TARGET
    );
    scenes::require_device_management(unit.pid)?;
    if stop.load(Ordering::Acquire) {
        return Ok(previous);
    }
    let current = layout(unit.pid).context(TARGET)?.snapshot(io)?;
    let mut receipt = if let Some(old) = previous {
        ensure!(
            old.last == current,
            "Headset or lighting changed. The current effect was left alone."
        );
        old
    } else {
        // Spectrum and multi-color modes have more hidden state. Require
        // the simple lit presets whose color and intensity we can prove.
        ensure!(
            current.mode != 0 && current.colour[3] != 0 && current.colour[..3] != [0; 3],
            "Headset lighting is disabled"
        );
        ensure!(
            matches!(current.mode, 1 | 0x0b),
            "Current headset effect cannot be edited safely"
        );
        Receipt {
            unit,
            saved: current,
            last: current,
            pending_mode: false,
        }
    };
    let mut expected = current;
    match target {
        Target::Inspect => ensure!(previous.is_none(), TARGET),
        Target::Dark => {
            ensure!(previous.is_some() && !receipt.changed(), CHANGED);
            // Off needs only the volatile mode byte (the editor also
            // uses mode 0). Keep RGB and intensity as ownership checks.
            expected.mode = 0;
        }
        Target::Color(rgb) => {
            expected.mode = 1;
            expected.colour[..3].copy_from_slice(&rgb);
        }
        Target::Restore => {
            ensure!(previous.is_some(), CHANGED);
            expected = receipt.saved;
        }
    }
    if current != expected || receipt.pending_mode {
        let staged = State {
            mode: current.mode,
            colour: expected.colour,
        };
        if current.colour == staged.colour || write_ram(io, &mut receipt, staged, stop, false)? {
            write_ram(io, &mut receipt, expected, stop, true)?;
        }
    }
    Ok(Some(receipt))
}
