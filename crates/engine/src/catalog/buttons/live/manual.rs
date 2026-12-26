//! A manual selection owns only the live values it actually changed. Store
//! reports rather than a second open HID handle or a guessed factory default.
use super::*;
use sensitivity::LiveDpi;

#[derive(Default)]
pub struct Applied {
    name: String,
    slot: Option<u8>,
    key: Option<Slot>,
    driver: Option<bool>,
    plate: Option<u8>,
    buttons: Vec<Change>,
    dpi: Option<LiveDpi>,
}

fn change_dpi(
    link: &mut Link,
    slot: u8,
    previous: Option<LiveDpi>,
    next: Option<[u16; 2]>,
) -> Result<Option<LiveDpi>> {
    if let Some(pair) = next {
        let mut change = LiveDpi::apply(link, slot, pair)?;
        if let Some(old) = previous {
            change.inherit(old);
        }
        return Ok(Some(change));
    }
    if let Some(old) = previous {
        old.release(link)?;
    }
    Ok(None)
}

impl Applied {
    pub(super) fn changed_buttons(&self) -> usize {
        self.buttons.len()
    }

    /// A confirmed stored button is the user's new baseline. Keep ownership
    /// of unrelated live edits and DPI until the next profile selection.
    pub fn stored_button(&mut self, target: Target) {
        self.buttons.retain(|c| c.target != target);
    }

    // Save in Customize changes the active overlay. Advance its expected
    // value without losing the original, or adopt a later external edit.
    pub fn edit(
        &mut self,
        editor: &mut crate::catalog::Session,
        target: Target,
        edit: super::super::Edit,
        wheel: Option<&super::super::WheelReview>,
    ) -> Result<[u8; 7]> {
        if self.slot != editor.observed().map(|(_, s)| s)
            || edit.overlay.as_deref() != Some(self.name.as_str())
            || edit.old[0] == 22
            || edit.binding.kind == ActionKind::Perfect180
        {
            return editor.checked_button(target, Some(edit), wheel);
        }
        let old = edit.old;
        let mut change = match self
            .buttons
            .iter()
            .find(|c| c.target == target && key_action(c.new) == key_action(old))
        {
            Some(c) => *c,
            None => {
                let (link, _) = editor.0.as_mut().context("Read controls first")?;
                ensure!(
                    link.pid == target.pid && Binding::from_report(&old).is_some(),
                    "Cannot restore the original button. Read it again."
                );
                Change::capture(link, target, old, old)?
            }
        };
        change.new = editor.checked_button(target, Some(edit), wheel)?;
        self.buttons.retain(|c| c.target != target);
        if let Some(count) = side_plate(target.pid, target.id)
            && self.plate.replace(count) != Some(count)
        {
            self.buttons
                .retain(|c| side_plate(c.target.pid, c.target.id).is_none());
        }
        if key_action(change.old) != key_action(change.new) {
            self.buttons.push(change);
        }
        Ok(change.new)
    }

    pub(super) fn select(
        mut link: Link,
        slot: Option<u8>,
        plan: Plan,
        previous: Option<&Self>,
    ) -> Result<Self> {
        let Plan {
            manual,
            plate,
            keys,
            dpi,
            expected_key,
            ..
        } = plan;
        let name = manual.map(|(name, _)| name).unwrap_or_default();
        // Slot 1 is the fixed default on these mice. Numbered user slots
        // can be replaced without a switch to another slot.
        let key = slot
            .filter(|&id| id > 1)
            .map(|id| onboard::active_key(&mut link, id).map(|(key, _)| key))
            .transpose()?;
        if let Some(expected) = expected_key {
            ensure!(
                key.as_ref() == Some(&expected),
                "The active profile was replaced"
            );
        }
        let previous = previous.filter(|s| s.slot == slot && s.key == key);
        let old_dpi = previous.and_then(|s| s.dpi);
        if keys.is_empty() && previous.is_none_or(|s| s.buttons.is_empty()) {
            let dpi = change_dpi(&mut link, slot.unwrap_or(1), old_dpi, dpi)?;
            return Ok(Self {
                name,
                slot,
                key,
                dpi,
                ..Default::default()
            });
        }

        let driver = onboard::driver_mode(&mut link, MOUSE)?;
        let previous = previous.filter(|s| s.driver.is_none_or(|mode| mode == driver));
        // A top-button-only profile can replace one that used a side plate.
        // Check the current plate before releasing any earlier side keys.
        let check_plate = if plate.is_none() && previous.is_some_and(|s| s.plate.is_some()) {
            Some(crate::wheel::plate(&mut link)?)
        } else {
            plate
        };
        let prior = previous
            .into_iter()
            .flat_map(|s| {
                s.buttons.iter().copied().filter(move |c| {
                    s.plate == check_plate || side_plate(c.target.pid, c.target.id).is_none()
                })
            })
            .collect::<Vec<_>>();
        let mut live = Active {
            route: super::LiveRoute::capture(&link),
            link,
            slot,
            key: key.clone(),
            plate: check_plate,
            driver,
            focus: None,
            changed: vec![],
        };
        let result = live.write(keys, &prior).and_then(|buttons| {
            let dpi = change_dpi(
                &mut live.link,
                slot.unwrap_or(1),
                previous.and_then(|s| s.dpi),
                dpi,
            )?;
            Ok(Self {
                name,
                slot,
                key,
                driver: Some(driver),
                plate,
                buttons,
                dpi,
            })
        });
        match result {
            Ok(next) => Ok(next),
            Err(e) => {
                if let Err(restore) = live.restore() {
                    bail!("{e:#}. {restore:#}");
                }
                Err(e)
            }
        }
    }

    pub fn release(&self, pid: u16, routes: &radio::Routes, id: u8) -> Result<()> {
        if self.slot != Some(id) {
            return Ok(());
        }
        let mut link = radio::controls(pid, routes)?;
        onboard::guard(&mut link, self.slot)?;
        let plan = Plan {
            expected_key: self.key.clone(),
            ..Plan::empty(pid)
        };
        Self::select(link, self.slot, plan, Some(self))?;
        Ok(())
    }
}
