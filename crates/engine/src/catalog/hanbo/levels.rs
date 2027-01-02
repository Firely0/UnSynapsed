//! The cooler has two independent percent registers and no profile selector.
//! Track their undimmed values separately. Restore only levels we still own.
use super::*;
use crate::brightness::{self, Memory, Scope};

pub(in crate::catalog) struct Levels<T: Wire = Pipe> {
    pub(super) session: Controller<T>,
    dimmed: Option<([u8; 2], [u8; 2])>,
}
impl Levels {
    pub(in crate::catalog) fn open() -> Result<Self> {
        Self::new(Controller::open()?)
    }
}
impl<T: Wire> Levels<T> {
    pub(super) fn new(session: Controller<T>) -> Result<Self> {
        let mut state = Self {
            session,
            dimmed: None,
        };
        state.read()?;
        Ok(state)
    }
    fn read(&mut self) -> Result<[u8; 2]> {
        match self.session.read(Control::CoolingLights)? {
            Value::CoolingLights(a, b) => Ok([a, b]),
            _ => bail!("Missing cooler brightness"),
        }
    }
    pub(in crate::catalog) fn override_levels(
        &self,
        controller: &mut Controller,
        rows: &mut Readings,
    ) {
        if let Some(([a, b], [x, y])) = self.dimmed {
            let show = |c: Control, v: &mut Value| {
                if c == Control::CoolingLights && *v == Value::CoolingLights(x, y) {
                    *v = Value::CoolingLights(a, b)
                }
            };
            for (c, v) in &mut controller.allowed {
                show(*c, v)
            }
            for (c, v) in rows {
                if let Ok(v) = v {
                    show(*c, v)
                }
            }
        }
    }
    /// Only display off and idle are available on this stationary device.
    pub(in crate::catalog) fn apply(&mut self, percent: u8) -> Result<()> {
        if percent == 100 {
            return self.release();
        }
        ensure!(percent == 0, "Unsupported cooler dimming rule");
        if self.dimmed.is_some() {
            return Ok(());
        }
        let levels = self.read()?;
        self.session.brightness(levels, [0; 2])?;
        self.dimmed = Some((levels, [0; 2]));
        Ok(())
    }
    pub(in crate::catalog) fn release(&mut self) -> Result<()> {
        let Some((normal, last)) = self.dimmed else {
            return Ok(());
        };
        let now = self.read()?;
        let restore = std::array::from_fn(|i| if now[i] == last[i] { normal[i] } else { now[i] });
        self.session.brightness(now, restore)?;
        self.dimmed = None;
        // A controller can bring back either channel itself. The channel
        // was left untouched and its value is already the intended one.
        ensure!(restore == normal, "Another app changed cooler brightness");
        Ok(())
    }
    pub(in crate::catalog) fn adjust(
        &mut self,
        memory: &mut Memory,
        scope: Scope<'_>,
    ) -> Result<u8> {
        ensure!(
            scope.slot.is_none() && scope.pid == PID,
            "Wrong cooler target"
        );
        let mut actual = self.read()?;
        let (mut normal, last) = self.dimmed.unwrap_or((actual, actual));
        ensure!(actual == last, "Cooler brightness changed");
        let values = [
            (0, brightness::level(normal[0])),
            (1, brightness::level(normal[1])),
        ];
        memory.adjust(scope, None, &values, |channel, from, to| {
            let i = usize::from(channel);
            let next = brightness::percent(to);
            if normal[i] == next {
                return Ok(());
            }
            ensure!(
                normal[i] == brightness::percent(from),
                "Cooler brightness changed"
            );
            if self.dimmed.is_none() {
                ensure!(self.read()? == actual, "Cooler brightness changed");
                let mut send = actual;
                send[i] = next;
                self.session.brightness(actual, send)?;
                actual = send;
            }
            normal[i] = next;
            Ok(())
        })?;
        if self.dimmed.is_some() {
            self.dimmed = Some((normal, last))
        }
        Ok(normal[0])
    }
}
