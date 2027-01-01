//! A manual selection owns only the live values it actually changed. Store
//! reports rather than a second open HID handle or a guessed factory default.
use super::*;
use sensitivity::LiveDpi;

#[derive(Default, Clone)]
pub struct Applied {
    name: String,
    slot: Option<u8>,
    key: Option<Slot>,
    driver: Option<bool>,
    plate: Option<u8>,
    buttons: Vec<Change>,
    dpi: Option<LiveDpi>,
}

/// In-memory record of a previously verified manual activation. No new
/// profile and no edited input can be substituted on a game handover.
#[derive(Clone)]
pub struct Suspended {
    plan: Plan,
    previous: Applied,
}

impl Suspended {
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn resume(&self, routes: &radio::Routes, selected: &Slot) -> Result<Applied> {
        self.resume_while(routes, selected, || Ok(()))
    }

    /// A later user choice can cancel a return during the slot and
    /// control reads. Check again before each live change.
    pub fn resume_while(
        &self,
        routes: &radio::Routes,
        selected: &Slot,
        approved: impl Fn() -> Result<()>,
    ) -> Result<Applied> {
        approved()?;
        let original = &self.previous;
        let mut live = original.checked_target(&self.plan, routes, selected)?;
        if let Some(dpi) = &original.dpi {
            ensure!(
                dpi.unchanged_baseline(&mut live.link)?,
                "The active mouse profile changed"
            );
        }
        let result = (|| {
            if !self.plan.keys.is_empty() {
                live.write_checked(
                    self.plan.keys.clone(),
                    &[],
                    Some(&original.buttons),
                    None,
                    &approved,
                )?;
            }
            if let Some(dpi) = &original.dpi {
                live.guard()?;
                dpi.reapply(&mut live.link, approved).context(Step::Dpi)?;
            }
            Ok(original.clone())
        })();
        result.map_err(|e| live.rollback(e))
    }
}

fn change_dpi(
    link: &mut Link,
    slot: u8,
    key: Option<&Slot>,
    previous: Option<&LiveDpi>,
    next: Option<[u16; 2]>,
) -> Result<Option<LiveDpi>> {
    if let Some(pair) = next {
        let mut change = LiveDpi::apply_for(link, slot, key, pair)?;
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
    fn checked_target(
        &self,
        plan: &Plan,
        routes: &radio::Routes,
        selected: &Slot,
    ) -> Result<Active> {
        ensure!(
            plan.manual
                .as_ref()
                .is_some_and(|(name, slot)| name == &self.name && *slot == self.slot)
                && self.slot == Some(selected.id)
                && self.key.as_ref() == (selected.id > 1).then_some(selected)
                && self.key == plan.expected_key
                && self.plate == plan.plate
                && self.driver != Some(true),
            "The active local profile changed"
        );
        let link = radio::controls(plan.pid, routes)?;
        let mut live = Active::overlay(link, self.slot, self.plate, None)?;
        ensure!(
            !live.driver && live.key == self.key,
            "The active mouse profile changed"
        );
        live.guard()?;
        Ok(live)
    }

    /// Capture only controls already active on the departing slot. A
    /// different value means ownership was lost before the game began.
    pub fn suspend(
        &self,
        plan: Plan,
        routes: &radio::Routes,
        selected: &Slot,
    ) -> Result<Suspended> {
        let mut live = self.checked_target(&plan, routes, selected)?;
        let mut matched = BTreeMap::new();
        let mut owned = 0;
        for key in &plan.keys {
            let target = Target {
                pid: plan.pid,
                id: key.id,
                shift: key.shift,
            };
            let current = target.read(&mut live.link)?;
            let (report, _) = key.report(&mut live.link, &mut matched, None)?;
            ensure!(
                key_action(current) == key_action(report),
                "The assignment changed outside UnSynapsed"
            );
            if let Some(change) = self.buttons.iter().find(|c| c.target == target) {
                ensure!(
                    key_action(change.new) == key_action(report),
                    "The active local profile changed"
                );
                change.check_original(&mut live.link)?;
                owned += 1;
            }
        }
        ensure!(
            owned == self.buttons.len(),
            "The active local profile changed"
        );
        ensure!(
            match &self.dpi {
                Some(dpi) => dpi.still_applied(&mut live.link, plan.dpi)?,
                None => plan.dpi.is_none(),
            },
            "The active mouse profile changed"
        );
        live.guard()?;
        Ok(Suspended {
            plan,
            previous: self.clone(),
        })
    }

    pub(super) fn changed_buttons(&self) -> usize {
        self.buttons.len()
    }

    /// A confirmed stored button is the user's new baseline. Keep ownership
    /// of unrelated live edits and DPI until the next profile selection.
    pub fn stored_button(&mut self, target: Target) {
        self.buttons.retain(|c| c.target != target);
    }

    /// The UI keeps the activation name across a local rename. The bank
    /// underneath it can be replaced without changing either displayed name.
    pub(in crate::catalog::buttons) fn check_edit(
        &self,
        link: &mut Link,
        name: &str,
        slot: Option<u8>,
    ) -> Result<()> {
        ensure!(
            name == self.name && slot == self.slot,
            "The active local profile changed"
        );
        ensure!(
            self.key.as_ref().is_none_or(Slot::identifies_bank),
            "The active profile was replaced"
        );
        check_bank(link, slot, self.key.as_ref(), self.driver)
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
        if edit.overlay.is_none() || edit.touches_turn() {
            return editor.button_for_profile(target, Some(edit), wheel, Some(self));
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
        change.new = editor.button_for_profile(target, Some(edit), wheel, Some(self))?;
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
        review: Option<&onboard::MacroPlan>,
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
            .map(|id| {
                onboard::active_key(&mut link, id)
                    .map(|(key, _)| key)
                    .context(Step::Slot)
            })
            .transpose()?;
        if let Some(expected) = expected_key {
            ensure!(
                key.as_ref() == Some(&expected),
                "The active profile was replaced"
            );
        }
        let previous = previous.filter(|s| s.slot == slot && s.key == key);
        let old_dpi = previous.and_then(|s| s.dpi.as_ref());
        if keys.is_empty() && previous.is_none_or(|s| s.buttons.is_empty()) {
            let dpi = change_dpi(&mut link, slot.unwrap_or(1), key.as_ref(), old_dpi, dpi)
                .context(Step::Dpi)?;
            return Ok(Self {
                name,
                slot,
                key,
                dpi,
                ..Default::default()
            });
        }

        let driver = onboard::driver_mode(&mut link, MOUSE).context(Step::Mode)?;
        let previous = previous.filter(|s| s.driver.is_none_or(|mode| mode == driver));
        // A top-button-only profile can replace one that used a side plate.
        // Check the current plate before releasing any earlier side keys.
        let check_plate = if plate.is_none() && previous.is_some_and(|s| s.plate.is_some()) {
            Some(crate::wheel::plate(&mut link).context(Step::Inventory)?)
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
        let changed = live.write_checked(keys, &prior, None, review, || Ok(()));
        let result = changed.and_then(|buttons| {
            let dpi = change_dpi(
                &mut live.link,
                slot.unwrap_or(1),
                key.as_ref(),
                previous.and_then(|s| s.dpi.as_ref()),
                dpi,
            )
            .context(Step::Dpi)?;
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
        result.map_err(|error| live.rollback(error))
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
        Self::select(link, self.slot, plan, Some(self), None)?;
        Ok(())
    }
}
