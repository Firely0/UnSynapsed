//! Store only the assignments in an explicitly confirmed onboard profile.
//! The destination ID is distinct from both the active profile and live map 0.
use super::*;

impl Link {
    pub(super) fn check_key_destination(&mut self, slot: u8, check: &ApplyCheck) -> Result<()> {
        let active = check.slot.context("Missing active mouse profile")?;
        ensure!((1..=5).contains(&slot), "Invalid stored profile slot");
        let ids = self.onboard_ids()?;
        ensure!(
            ids.contains(&slot) && ids.contains(&active),
            "Onboard profile inventory changed. Refresh the mouse."
        );
        check.verify_profile(self)
    }

    // Normalize nested calls in the copy used for hardware comparison only.
    // Ignore unrelated drafts, which can include non-uploadable actions.
    fn saved_macros(p: &Profile, local: &[Sequence]) -> Result<Vec<Sequence>> {
        // Firmware can renumber slots. A legacy ID without its expected
        // name is not enough to persist a reference to that macro.
        for (&key, binding) in &p.maps {
            if binding.kind.is_macro() && binding.value != 0 {
                ensure!(
                    p.macro_names
                        .get(&key)
                        .is_some_and(|n| !n.trim().is_empty()),
                    "Cannot verify the macro on button {key}. Reassign it in Customize."
                );
            }
        }
        let names: std::collections::BTreeSet<_> = p.local_names().collect();
        local
            .iter()
            .filter(|seq| names.contains(&seq.name))
            .map(|seq| Ok(seq.resolved(local)?.into_owned()))
            .collect()
    }

    /// Read-only review. A revision needs a fresh slot even if its name exists.
    pub(crate) fn review_profile_keys(
        &mut self,
        destination: u8,
        p: &Profile,
        local: &[Sequence],
    ) -> Result<Vec<PendingUpload>> {
        let check = self.prepare_apply(Area::Keys, p)?;
        self.check_key_destination(destination, &check)?;
        self.key_plan(destination, p, true)?;
        let sequences = Self::saved_macros(p, local)?;
        let plan = self.plan_macros(p, &sequences, true)?;
        self.check_key_destination(destination, &check)?;
        Ok(plan.pending())
    }

    /// Recheck the approved upload list here too. A macro that existed at
    /// review time may have disappeared before this slot's turn.
    pub(crate) fn store_profile_keys(
        &mut self,
        destination: &Slot,
        active: u8,
        p: &Profile,
        local: &[Sequence],
        approved_uploads: &[PendingUpload],
    ) -> Result<()> {
        let slot = destination.id;
        let mut check = self.prepare_apply(Area::Keys, p)?;
        check.identity = Some(destination.clone());
        ensure!(check.slot == Some(active), "Active profile changed");
        self.check_key_destination(slot, &check)?;
        let original = self.key_plan(slot, p, true)?;
        let sequences = Self::saved_macros(p, local)?;
        let plan = self.plan_macros(p, &sequences, true)?;
        for upload in &plan.pending() {
            ensure!(
                approved_uploads.contains(upload),
                "“{}” now needs an upload. Review the profile again.",
                upload.sequence.name
            );
        }
        self.check_key_destination(slot, &check)?;

        let mut resolved = p.clone();
        self.resolve_plan(plan, &mut check, &mut resolved)?;
        // Uploading can take seconds. Recheck names, IDs, macro events and
        // every affected button before the first persistent assignment.
        let changes = self.key_plan(slot, &resolved, false)?;
        ensure!(
            changes.len() == original.len()
                && changes
                    .iter()
                    .zip(&original)
                    .all(|(a, b)| { a.0 == b.0 && key_action(a.1) == key_action(b.1) }),
            "Stored assignments changed. Review the profile again."
        );
        self.check_key_destination(slot, &check)?;
        self.commit_keys(&check, slot, changes)
            .with_context(|| format!("Could not verify assignments in onboard slot {slot}"))?;
        self.check_key_destination(slot, &check)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;
    use crate::simulation::{header_page, named_bank};
    use std::{cell::RefCell, rc::Rc};

    type Writes = Rc<RefCell<Vec<[u8; 90]>>>;
    struct Stored {
        inner: Box<dyn Transport>,
        writes: Writes,
        reply: Option<[u8; 90]>,
        lose_ack: bool,
        replace_after: Option<usize>,
    }

    impl Transport for Stored {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            if d[7] < 128 {
                self.writes.borrow_mut().push(*d);
            }
            self.inner.send(d)?;
            let mut reply = self.inner.recv()?;
            let mut bank = named_bank(2);
            if self
                .replace_after
                .is_some_and(|n| self.writes.borrow().len() >= n)
            {
                bank.identity = Some([9; 16]);
            }
            let bytes: &[u8] = match [d[6], d[7]] {
                [5, 0x8a] => &[5],
                [5, 0x80] => &[2],
                [5, 0x81] => &[5, 1, 2],
                [5, 0x88] => &header_page(d, &bank),
                [2, 0x8c] => {
                    // Real stored maps can return the last layer written
                    // even when GET returned the requested layer's action.
                    reply[10] ^= 1;
                    &[]
                }
                [2, 12] if self.lose_ack => {
                    self.lose_ack = false;
                    bail!("Lost assignment acknowledgment")
                }
                _ => &[],
            };
            if !bytes.is_empty() {
                reply[5] = bytes.len() as u8;
                reply[8..8 + bytes.len()].copy_from_slice(bytes);
            }
            reply[88] = reply[2..88].iter().fold(0, |v, x| v ^ x);
            self.reply = Some(reply);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.reply.context("No simulated reply")
        }
    }

    fn device(link: Link, lose_ack: bool) -> (Link, Writes) {
        scripted(link, lose_ack, None)
    }

    fn scripted(link: Link, lose_ack: bool, replace_after: Option<usize>) -> (Link, Writes) {
        let writes = Writes::default();
        let l = Link {
            pid: link.pid,
            io: Box::new(Stored {
                inner: link.io,
                writes: writes.clone(),
                reply: None,
                lose_ack,
                replace_after,
            }),
        };
        (l, writes)
    }

    #[test]
    fn profile_cycle_only_writes_target_slot_and_requested_layer() {
        let (mut l, writes) = device(crate::simulation::mock_with_inventory(), true);
        let mut p = Profile::default();
        p.maps.insert(
            128,
            Binding {
                value: 4,
                ..Binding::new(ActionKind::Profile)
            },
        );
        p.maps.insert(14, Binding::new(ActionKind::SavedSetting));
        let other = l.key(2, 384).unwrap();
        let live = l.key(0, 128).unwrap();
        let active = l.key(1, 128).unwrap();
        assert!(l.review_profile_keys(2, &p, &[]).unwrap().is_empty());
        assert!(writes.borrow().is_empty());
        l.store_profile_keys(&named_bank(2), 1, &p, &[], &[])
            .unwrap();
        l.store_profile_keys(&named_bank(2), 1, &p, &[], &[])
            .unwrap();
        assert_eq!(writes.borrow().len(), 1);
        assert_eq!(
            &writes.borrow()[0][5..18],
            &[10, 2, 12, 2, 128, 0, 7, 1, 4, 0, 0, 0, 0]
        );
        assert_eq!(l.key(2, 128).unwrap(), [7, 1, 4, 0, 0, 0, 0]);
        assert_eq!(l.key(2, 384).unwrap(), other);
        assert_eq!(l.key(0, 128).unwrap(), live);
        assert_eq!(l.key(1, 128).unwrap(), active);
    }

    #[test]
    fn macro_review_requires_the_exact_revision_and_preserves_the_old_id() {
        let (mut l, writes) = device(crate::simulation::mock_with_inventory(), false);
        let mut p = Profile::default();
        let mut local = [Sequence {
            name: "Example".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        }];
        for key in [65, 322] {
            p.maps.insert(
                key,
                Binding {
                    value: 0,
                    ..Binding::new(ActionKind::MacroRepeat)
                },
            );
            p.macro_names.insert(key, local[0].name.clone());
        }
        let approved = l.review_profile_keys(2, &p, &local).unwrap();
        assert_eq!(
            approved,
            [PendingUpload {
                sequence: local[0].clone(),
                keep: vec![]
            }]
        );
        let mut other = approved.clone();
        "Other".clone_into(&mut other[0].sequence.name);
        for subset in [vec![], other] {
            let err = l
                .store_profile_keys(&named_bank(2), 1, &p, &local, &subset)
                .unwrap_err();
            assert!(err.to_string().contains("needs an upload"));
        }
        for (slot, active) in [(0, 1), (3, 1), (2, 2)] {
            assert!(
                l.store_profile_keys(&named_bank(slot), active, &p, &local, &approved)
                    .is_err()
            );
        }
        p.maps.insert(1, Binding::new(ActionKind::Disabled));
        assert!(
            l.store_profile_keys(&named_bank(2), 1, &p, &local, &approved)
                .is_err()
        );
        p.maps.remove(&1);
        assert!(writes.borrow().is_empty());
        // An upload can finish after the reviewed bank has been replaced.
        // Preserve the new macro but never attach it to the replacement.
        let (mut changed, attempts) =
            scripted(crate::simulation::mock_with_inventory(), false, Some(1));
        let error = changed
            .store_profile_keys(&named_bank(2), 1, &p, &local, &approved)
            .unwrap_err();
        assert!(format!("{error:#}").contains("replaced"), "{error:#}");
        assert_eq!(changed.macro_ids().unwrap(), [1]);
        assert!(attempts.borrow().iter().all(|packet| packet[6] == 6));
        l.store_profile_keys(&named_bank(2), 1, &p, &local, &approved)
            .unwrap();
        assert_eq!(l.macro_ids().unwrap(), [1]);
        for key in [65, 322] {
            assert_eq!(l.key(2, key).unwrap(), [3, 3, 0, 1, 1, 0, 0]);
        }
        writes.borrow_mut().clear();
        assert!(l.review_profile_keys(2, &p, &local).unwrap().is_empty());
        l.store_profile_keys(&named_bank(2), 1, &p, &local, &[])
            .unwrap();
        let mut stale = p.clone();
        stale.maps.get_mut(&65).unwrap().value = 1;
        stale.macro_names.remove(&65);
        assert!(l.review_profile_keys(2, &stale, &local).is_err());
        assert!(
            l.store_profile_keys(&named_bank(2), 1, &stale, &local, &approved)
                .is_err()
        );
        local[0].steps.push(Step::Delay(10));
        let changed = l.review_profile_keys(2, &p, &local).unwrap();
        assert_eq!(changed[0].keep, [1]);
        assert!(
            l.store_profile_keys(&named_bank(2), 1, &p, &local, &approved)
                .is_err()
        );
        let mut stale = changed.clone();
        stale[0].keep.clear();
        assert!(
            l.store_profile_keys(&named_bank(2), 1, &p, &local, &stale)
                .is_err()
        );
        assert!(writes.borrow().is_empty());
        l.store_profile_keys(&named_bank(2), 1, &p, &local, &changed)
            .unwrap();
        assert_eq!(l.macro_ids().unwrap(), [1, 2]);
        assert!(
            approved[0]
                .sequence
                .matches_onboard(&l.read_macro(1).unwrap())
        );
        assert!(local[0].matches_onboard(&l.read_macro(2).unwrap()));
        assert_eq!(l.key(2, 65).unwrap()[2..4], [0, 2]);
        assert!(l.review_profile_keys(2, &p, &local).unwrap().is_empty());
    }

    #[test]
    fn replacement_stops_later_assignments_and_rollback() {
        let mut p = Profile::default();
        for key in [64, 65] {
            p.maps.insert(key, Binding::new(ActionKind::DoubleClick));
        }
        for after in [0, 1, 2] {
            let (mut link, writes) = scripted(crate::simulation::mock(true), false, Some(after));
            assert!(
                link.store_profile_keys(&named_bank(2), 1, &p, &[], &[])
                    .is_err()
            );
            assert_eq!(writes.borrow().len(), after);
        }
    }

    #[test]
    fn failed_batch_rolls_back_only_confirmed_assignments_in_the_same_slot() {
        let (mut l, writes) = device(crate::simulation::mock(true), false);
        let mut p = Profile::default();
        for key in [64, 65] {
            p.maps.insert(key, Binding::new(ActionKind::DoubleClick));
        }
        let before = l.key(2, 64).unwrap();
        assert!(
            l.store_profile_keys(&named_bank(2), 1, &p, &[], &[])
                .is_err()
        );
        assert_eq!(l.key(2, 64).unwrap(), before);
        let ids = writes
            .borrow()
            .iter()
            .map(|d| (d[8], d[9]))
            .collect::<Vec<_>>();
        assert_eq!(ids, [(2, 64), (2, 65), (2, 64)]);
    }
}
