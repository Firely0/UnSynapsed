//! Read-only --read-controls diagnostics for high-speed mice. Trace the
//! actual GETs even when validation rejects the replies. Never dump a
//! feature report, its padding or bytes from unrelated operations.
use super::{Control, Link, MOUSE, PRODUCTS, Product, Value, onboard};
use crate::catalog::{Readings, firmware, verified_controls};
use crate::link::{ReadOnly, Transport, valid_checksum};
use anyhow::{Result, ensure};
use std::{cell::RefCell, rc::Rc};

pub fn direct(pid: u16) -> Option<&'static Product> {
    PRODUCTS.get(&pid).filter(|p| {
        p.family == "Mouse"
            && !p.dedicated()
            && !p.bluetooth
            && p.controls.iter().any(|c| {
                matches!(
                    c,
                    Control::FastPolling {
                        store_tx: Some(_),
                        ..
                    }
                )
            })
    })
}

#[derive(Default)]
struct Trace {
    current: Option<(u8, u8)>,
    stages: Option<u8>,
    rows: Vec<String>,
}
struct Monitor {
    inner: ReadOnly,
    trace: Rc<RefCell<Trace>>,
}
impl Transport for Monitor {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.inner.paired_receiver()
    }
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        let mut log = self.trace.borrow_mut();
        log.current = (b[1] == MOUSE && b[6..8] == [0, 0xc0]).then_some((b[5], b[8]));
        log.stages =
            (b[1] == MOUSE && b[6..8] == [4, 0x86] && (1..=5).contains(&b[8])).then_some(b[8]);
        if let Some((len, slot)) = log.current {
            log.rows.push(format!(
                "Polling GET 1F 00/C0 len={len} selector={slot}  no matching reply"
            ));
        }
        self.inner.send(b)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let b = self.inner.recv()?;
        let mut log = self.trace.borrow_mut();
        if let Some(slot) = log.stages
            && b[0] == 2
            && b[1] == MOUSE
            && b[6..8] == [4, 0x86]
            && b[8] == slot
            && valid_checksum(&b)
            && let Some(body) = b[8..88].get(..usize::from(b[5]))
            && let Some(summary) = super::super::stages::diagnostic(body)
        {
            log.rows.push(format!("DPI stages {slot}: {summary}"));
        }
        if b[1] == MOUSE
            && b[6..8] == [0, 0xc0]
            && let Some((len, slot)) = log.current
            && let Some(last) = log.rows.last_mut()
        {
            let check = if valid_checksum(&b) { "ok" } else { "invalid" };
            let bytes = &b[8..8 + usize::from(b[5].min(2))];
            *last = format!(
                "Polling GET 1F 00/C0 len={len} selector={slot}  status={:02X} len={} data={bytes:02X?} checksum={check}",
                b[0], b[5]
            );
        }
        Ok(b)
    }
}

pub fn read(p: &Product, mut link: Link) -> Result<(Readings, String)> {
    ensure!(
        p.pid == link.pid && p.family == "Mouse",
        "Mouse connection changed"
    );
    let receiver = link.io.paired_receiver();
    let trace = Rc::new(RefCell::new(Trace::default()));
    link.io = Box::new(Monitor {
        inner: ReadOnly(link.io),
        trace: trace.clone(),
    });
    let versions = firmware::diagnostic_versions(&mut link);
    let version =
        |v: Option<firmware::Version>| v.map_or_else(|| "unavailable".into(), |v| v.to_string());
    let mut lines = vec![format!("Mouse firmware  {}", version(versions.device))];
    if receiver.is_none() && p.mouse_receiver() {
        lines.push(format!("Receiver firmware  {}", version(versions.receiver)));
    }
    let (before, rows, _) = verified_controls(p, &mut link)?;
    // verified_controls already attempted the independent stored GET. Do
    // not probe a second time or mix values from different samples.
    if let Some((c, Ok(Value::Polling(live)))) = rows.iter().find(|(c, result)| {
        matches!(
            c,
            Control::FastPolling {
                store_tx: Some(_),
                ..
            }
        ) && c.profile_polling_slot().is_none()
            && result.is_ok()
    }) {
        let slot = onboard::active(&mut link)?;
        ensure!(
            Some(slot) == before || before.is_none(),
            "Active profile changed during read"
        );
        let saved = match c.saved_polling().filter(|(id, _)| *id == slot) {
            Some((_, hz)) if hz != *live => format!("{hz} Hz (live {live} Hz)"),
            Some((_, hz)) => format!("{hz} Hz"),
            _ => "unavailable".into(),
        };
        onboard::guard(&mut link, before)?;
        lines.push(format!("Stored polling profile {slot}  {saved}"));
    }
    ensure!(
        link.io.paired_receiver() == receiver,
        "Receiver pairing changed during read."
    );
    // Fast polling bypasses the direct CLI session. Let the layer
    // diagnostic decide which connections support its read-only checks.
    if let Some(report) =
        crate::catalog::Session::from_controls(link, vec![], before).button_layer_diagnostic()
    {
        lines.push(report);
    }
    let mut log = trace.borrow_mut();
    log.rows.dedup();
    lines.append(&mut log.rows);
    Ok((rows, lines.join("\n")))
}
