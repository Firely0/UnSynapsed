//! The 2024 Blade 16 accepts a normal Static preset without showing the
//! selected color. Use its volatile 6×16 standard matrix for this action.
use super::{Control, Link, Value};
use anyhow::{Context, Result, ensure};

pub const PID: u16 = 0x02b7;
const BACKLIGHT: Control = Control::Zone { tx: 31, zone: 5 };

pub(in crate::catalog) struct Frame {
    guard: (Control, Value),
    color: [u8; 3],
}

// A readable keyboard endpoint is required even if effect discovery failed.
// A logo, stored profile or another laptop's lighting cannot unlock a frame.
fn keyboard(pid: u16, rows: &[(Control, Value)]) -> Option<(Control, Value)> {
    if pid != PID {
        return None;
    }
    [BACKLIGHT, Control::BladeBrightness]
        .into_iter()
        .find_map(|control| {
            let mut matches = rows.iter().filter(|(c, _)| *c == control);
            let &row = matches.next()?;
            (matches.next().is_none() && matches!(row.1, Value::Brightness(_))).then_some(row)
        })
}

pub fn available(pid: u16, rows: &[(Control, Value)]) -> bool {
    keyboard(pid, rows).is_some()
}

impl Frame {
    pub(in crate::catalog) fn prepare(
        pid: u16,
        rows: &[(Control, Value)],
        color: [u8; 3],
    ) -> Result<Self> {
        let guard = keyboard(pid, rows).context("Read the keyboard brightness first.")?;
        Ok(Self { guard, color })
    }

    pub(in crate::catalog) fn confirmation(&self) -> String {
        let [r, g, b] = self.color;
        format!(
            "\nSend #{r:02X}{g:02X}{b:02X} to the entire keyboard? This replaces the current live effect. The color cannot be read back or restored automatically and may reset on sleep or reconnect. Brightness and onboard profiles stay unchanged."
        )
    }

    pub(in crate::catalog) fn apply(
        &self,
        link: &mut Link,
        allowed: &[(Control, Value)],
    ) -> Result<()> {
        let (control, before) = self.guard;
        ensure!(
            link.pid == PID && allowed.contains(&self.guard) && control.read(link)? == before,
            "Keyboard lighting changed. Read controls again."
        );
        let mut data = [0u8; 4 + 16 * 3];
        data[0] = 0xff;
        data[3] = 15;
        for key in data[4..].chunks_exact_mut(3) {
            key.copy_from_slice(&self.color);
        }
        for row in 0..6 {
            data[1] = row;
            // The firmware requires a 70-byte report payload, padded after column 15.
            link.request(0xff, 3, 11, 70, &data)
                .with_context(|| format!("Keyboard row {} was not acknowledged", row + 1))?;
        }
        link.request(0xff, 3, 10, 2, &[5, 0])
            .context("Keyboard did not confirm frame activation")?;
        Ok(())
    }
}

// Only these volatile, idempotent packets may be resent on an explicit BUSY.
pub(crate) fn retry_busy(pid: u16, cmd: &[u8; 90]) -> bool {
    pid == PID
        && cmd[1] == 0xff
        && matches!(
            &cmd[5..],
            [70, 3, 11, 0xff, 0..=5, 0, 15, ..] | [2, 3, 10, 5, 0, ..]
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{Session, quick_lighting::Plan},
        link::Transport,
    };
    use std::{cell::RefCell, rc::Rc};

    const COLOR: [u8; 3] = [5, 91, 213];
    struct Keyboard {
        writes: Rc<RefCell<Vec<[u8; 90]>>>,
        reply: [u8; 90],
        level: u8,
        fail: Option<u8>,
    }
    impl Transport for Keyboard {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            let mut reply = *data;
            reply[0] = 2;
            match &data[1..] {
                [31, _, _, _, 3, 3, 0x83, 1, 5, ..] | [31, _, _, _, 3, 15, 0x84, 0, 5, ..] => {
                    reply[10] = self.level
                }
                [0xff, _, _, _, 70, 3, 11, 0xff, row, 0, 15, ..] => {
                    let mut writes = self.writes.borrow_mut();
                    if *row == 1 {
                        reply[0] = self.fail.unwrap_or(if writes.len() == 1 { 1 } else { 2 });
                    }
                    writes.push(*data);
                }
                [0xff, _, _, _, 2, 3, 10, 5, 0, ..] => self.writes.borrow_mut().push(*data),
                _ => panic!("Unexpected keyboard command"),
            }
            reply[88] = reply[2..88].iter().fold(0, |v, x| v ^ x);
            self.reply = reply;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }

    fn send(guard: Control, level: u8, fail: Option<u8>, success: bool) -> Vec<[u8; 90]> {
        let rows = vec![(guard, Value::Brightness(120))];
        let plan = Plan::build(PID, &rows, None, Some(Value::Effect(1, COLOR))).unwrap();
        assert!(plan.external());
        assert!(plan.confirmation().contains("#055BD5"));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let link = Link {
            pid: PID,
            io: Box::new(Keyboard {
                writes: writes.clone(),
                reply: [0; 90],
                level,
                fail,
            }),
        };
        let mut session = Session::from_controls(link, rows, None);
        assert_eq!(session.apply_quick_lighting(plan).is_ok(), success);
        writes.take()
    }

    #[test]
    fn static_frame_is_padded_and_activated_only_after_six_acknowledged_rows() {
        for guard in [Control::BladeBrightness, BACKLIGHT] {
            let writes = send(guard, 120, None, true);
            assert_eq!(writes.len(), 8);
            assert_eq!(writes[1], writes[2]); // row 1 was busy once
            for (packet, row) in writes.iter().zip([0, 1, 1, 2, 3, 4, 5]) {
                assert_eq!(packet[9], row);
                assert!(packet[12..60].chunks_exact(3).all(|v| v == COLOR));
                assert!(packet[60..88].iter().all(|v| *v == 0));
            }
            assert_eq!(&writes[7][5..10], &[2, 3, 10, 5, 0]);
            assert!(!retry_busy(0x29f, &writes[0]));
        }
    }

    #[test]
    fn stale_brightness_or_partial_frames_do_not_activate() {
        assert!(!available(0x29f, &[(BACKLIGHT, Value::Brightness(120))]));
        assert!(!available(
            PID,
            &[(Control::Zone { tx: 31, zone: 4 }, Value::Brightness(120))]
        ));
        assert!(send(BACKLIGHT, 50, None, false).is_empty());
        for (fail, count) in [(5, 2), (1, 4), (0, 2)] {
            let writes = send(BACKLIGHT, 120, Some(fail), false);
            assert_eq!(writes.len(), count);
            assert!(writes.iter().all(|packet| packet[7] == 11));
        }
    }
}
