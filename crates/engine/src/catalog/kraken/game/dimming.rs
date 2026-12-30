//! Kraken Ultimate and Kitty V2 display/idle rules. Snapshot the same
//! RAM as the native editor, queue one mode transition, never queue colors.
//! Every dark and wake checks both registers before and after the write.
use super::*;

pub(in crate::catalog) struct Dimmer {
    unit: Unit,
    receipt: Receipt,
    pending: Option<(bool, Task)>,
}

impl Dimmer {
    pub(in crate::catalog) fn detach(pid: u16, editor: &mut Editor) {
        if let Some(unit) = scenes::lighting_arrival(pid) {
            detach(unit, editor);
        }
    }
    pub(in crate::catalog) fn start(unit: Unit) -> Result<Self> {
        ensure!(matches!(unit.pid, 0x0527 | 0x0560), TARGET);
        let deadline = Instant::now() + FRAME_LIMIT;
        let receipt = Task::start(unit, deadline, None, Target::Inspect)?
            .result(Some(deadline))?
            .flatten()
            .context(CHANGED)?;
        Ok(Self {
            unit,
            receipt,
            pending: None,
        })
    }

    fn collect(&mut self, until: Option<Instant>) -> Result<()> {
        if let Some((_, pending)) = &self.pending
            && let Some(receipt) = pending.result(until)?
        {
            self.receipt = receipt.context(CHANGED)?;
            self.pending = None;
        }
        Ok(())
    }
    pub(in crate::catalog) fn settle(&mut self) -> Result<()> {
        self.collect(Some(Instant::now() + FRAME_LIMIT))
    }
    pub(in crate::catalog) fn overlay(&self, editor: &mut Editor, rows: &mut Readings) {
        if scenes::same_arrival(self.unit.pid, Some(self.unit))
            && let Some(s) = detach(self.unit, editor)
            && self.pending.is_none()
        {
            self.receipt.overlay(s, rows);
        }
    }

    pub(in crate::catalog) fn apply(&mut self, dark: bool) -> Result<()> {
        if let Some((requested, task)) = &self.pending
            && *requested != dark
        {
            // A wake can overtake the first read. The task still confirms
            // any mode write that was already sent before cancellation.
            task.cancel();
        }
        self.collect(None)?;
        if self.pending.is_none() && self.receipt.changed() != dark {
            let target = if dark { Target::Dark } else { Target::Restore };
            let task = Task::start(
                self.unit,
                Instant::now() + FRAME_LIMIT,
                Some(self.receipt),
                target,
            )?;
            self.pending = Some((dark, task));
        }
        Ok(())
    }

    pub(in crate::catalog) fn stop(&mut self) -> Result<()> {
        let limit = Instant::now() + STOP_LIMIT;
        let deadline = scenes::recovery_deadline().map_or(limit, |d| limit.min(d));
        if let Some((true, pending)) = &self.pending {
            pending.cancel();
        }
        self.collect(Some(deadline))?;
        if self.receipt.changed() {
            let task = Task::start(self.unit, deadline, Some(self.receipt), Target::Restore)?;
            let receipt = task.result(Some(deadline))?.flatten().context(CHANGED)?;
            ensure!(!receipt.changed(), CHANGED);
        }
        Ok(())
    }
}
