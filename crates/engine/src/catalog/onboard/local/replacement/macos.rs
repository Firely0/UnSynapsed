//! macOS grants exclusivity per IOHIDDevice, not per key. Only seize the
//! separately validated, unnumbered wheel on the keyboard's USB interface 2.
//! No keyboard event tap, media-key monitor or shared mouse is involved.
mod switches;
use super::super::Sample;
use super::{Listener, Plan, Result, ensure};
use crate::catalog::onboard::output::macos::{media_events, scroll};
use crate::mac::LocalInput;
pub(super) use switches::Pad;

pub(in crate::catalog::onboard::local) struct Capture {
    device: LocalInput,
    pan: bool,
    plan: Plan,
}

impl Capture {
    pub(in crate::catalog::onboard::local) fn open(
        pid: u16,
        plan: Plan,
        listener: &mut Listener,
    ) -> Result<Self> {
        let passthrough = !plan.takes(-1) || !plan.takes(1);
        let (device, pan) = listener.take_wheel(pid, passthrough)?;
        Ok(Self { device, pan, plan })
    }

    pub(in crate::catalog::onboard::local) fn check(&self, sample: Sample<'_>) -> Result<()> {
        ensure!(
            !matches!(sample, Sample::Pulse(_) | Sample::Media(-1 | 1)),
            "The keyboard still sends a separate volume or scroll event. Replacement stopped."
        );
        Ok(())
    }

    pub(in crate::catalog::onboard::local) fn drain(
        &mut self,
        mut send: impl FnMut(i8) -> Result<()>,
    ) -> Result<()> {
        let mut buf = [0; 256];
        for _ in 0..64 {
            let n = self.device.read(&mut buf)?;
            if n == 0 {
                break;
            }
            let Some((delta, pan)) = crate::catalog::onboard::wheel::rotation(&buf[..n], self.pan)
            else {
                anyhow::bail!(
                    "The keyboard wheel interface began sending other mouse controls. Replacement stopped."
                )
            };
            let sign = delta.signum();
            let selected = self.plan.takes(sign);
            scroll(
                if self.plan.media || selected {
                    0
                } else {
                    delta
                },
                pan,
            )?;
            if selected || self.plan.media {
                for step in super::detents(delta.into()) {
                    if selected {
                        send(step)?;
                    } else {
                        media_events(
                            if self.plan.convert(step) > 0 {
                                0xe9
                            } else {
                                0xea
                            },
                            &[true, false],
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
}
