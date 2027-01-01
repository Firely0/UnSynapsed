//! Onboard macro reads, uploads and conservative recovery of failed writes.
use super::*;
use std::collections::BTreeSet;
mod storage;
pub use storage::{MacroMemory, MacroStorage};

// Keep the original header and bytes out of user-facing messages. Neither
// the numeric slot nor the displayed name identifies an onboard macro.
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteTicket {
    pub id: u16,
    pub name: String,
    pub references: Option<usize>,
    route: u16,
    header: Vec<u8>,
    data: Vec<u8>,
}

impl fmt::Debug for DeleteTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeleteTicket")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

const MAX_MACROS: usize = 512;

fn space_for(data: &[u8]) -> usize {
    MacroMemory::allocation(data.len())
}

// Use the requested layer. The device may echo an unrelated, earlier write.
pub(super) fn assignment_location(model: &Model, slot: u8, key: u16) -> String {
    let profile = if slot == 0 {
        "live profile (slot 0)".to_owned()
    } else {
        format!("profile {slot}")
    };
    let layer = if key < 256 { "Standard" } else { "Hypershift" };
    let id = key as u8;
    let button = if let Some((_, name)) = model.buttons.iter().find(|(k, _)| *k == id) {
        format!("{name} (button ID {id})")
    } else if let Some(&(base, count)) = model
        .plates
        .iter()
        .find(|&&(first, n)| (first..first + n).contains(&id))
    {
        let label = if count == 2 { id } else { id - base + 1 };
        format!("{count}-button plate, button {label} (ID {id})")
    } else {
        format!("button ID {id}")
    };
    format!("{profile}, {layer}, {button}")
}

// A changed header or byte count rules out a match before a potentially
// long body read. Neither can authorize an assignment without the digest
// of the full header and event stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MacroStamp {
    header: [u8; 32],
    size: usize,
    digest: [u8; 32],
}

fn header_digest(header: &[u8]) -> Result<[u8; 32]> {
    use ring::digest::{SHA256, digest};
    Ok(digest(&SHA256, header).as_ref().try_into()?)
}

fn stamp(header: &[u8], data: &[u8]) -> Result<MacroStamp> {
    use ring::digest::{Context, SHA256};
    let mut hash = Context::new(&SHA256);
    hash.update(header);
    hash.update(data);
    Ok(MacroStamp {
        header: header_digest(header)?,
        size: data.len(),
        digest: hash.finish().as_ref().try_into()?,
    })
}

enum Recovery {
    Verified(MacroStamp),
    Removed,
}

// The name lookup is also the opening header of a stable read. Borrow
// the link until the caller either skips this ID or checks its events.
pub(crate) struct MacroCandidate<'a> {
    link: &'a mut Link,
    id: u16,
    header: Vec<u8>,
    name: String,
}

impl MacroCandidate<'_> {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn matching_stamp(self, seq: &Sequence) -> Result<Option<MacroStamp>> {
        let data = self.link.stable_macro_data(self.id, &self.header)?;
        // Accept firmware delay encodings by comparing decoded events.
        // Keep the exact bytes that matched for every subsequent check.
        let actual = Sequence::decode(self.name, &data)?;
        seq.matches_onboard(&actual)
            .then(|| stamp(&self.header, &data))
            .transpose()
    }
}

impl Link {
    pub fn macro_ids(&mut self) -> Result<Vec<u16>> {
        let n = word(&cmd::MACRO_COUNT.read(self, 2, &[])?, 0)? as usize;
        ensure!(n <= MAX_MACROS, "Unexpected macro count");
        let mut ids = Vec::with_capacity(n);
        while ids.len() < n {
            let size = (n - ids.len()).min(32);
            let d = cmd::MACRO_IDS.read(
                self,
                (size * 2 + 4) as u8,
                &(ids.len() as u16).to_be_bytes(),
            )?;
            ensure!(
                word(&d, 2)? as usize == size,
                "Unexpected macro list length"
            );
            for i in 0..size {
                let v = word(&d, 4 + 2 * i)?;
                ensure!(v > 0 && !ids.contains(&v), "Invalid macro ID");
                ids.push(v)
            }
        }
        Ok(ids)
    }
    fn macro_size(&mut self, id: u16) -> Result<usize> {
        let reply = cmd::MACRO_SIZE.read(self, 6, &id.to_be_bytes())?;
        let size = u32::from_be_bytes(number(&reply, 2)?) as usize;
        ensure!((1..=131072).contains(&size), "Invalid macro length");
        Ok(size)
    }
    fn macro_chunks(&mut self, id: u16, size: usize, mut consume: impl FnMut(&[u8])) -> Result<()> {
        let mut request = [0; 7];
        request[..2].copy_from_slice(&id.to_be_bytes());
        for offset in (0..size).step_by(64) {
            let n = (size - offset).min(64);
            request[2..6].copy_from_slice(&(offset as u32).to_be_bytes());
            request[6] = n as u8;
            let d = cmd::MACRO_DATA.read(self, (7 + n) as u8, &request)?;
            consume(d.get(7..7 + n).context("Truncated macro data")?);
        }
        Ok(())
    }
    fn macro_data(&mut self, id: u16) -> Result<Vec<u8>> {
        let size = self.macro_size(id)?;
        let mut data = Vec::with_capacity(size);
        self.macro_chunks(id, size, |chunk| data.extend_from_slice(chunk))?;
        Ok(data)
    }
    fn macro_header(&mut self, id: u16) -> Result<Vec<u8>> {
        let [a, b] = id.to_be_bytes();
        let mut head = vec![];
        for offset in [0, 64] {
            let d = cmd::MACRO_HEADER.read(self, 70, &[a, b, 0, offset])?;
            head.extend_from_slice(d.get(6..70).context("Incomplete metadata")?);
            if offset == 0 && head[20..].contains(&0) {
                break;
            }
        }
        Ok(head)
    }

    pub fn macro_name(&mut self, id: u16) -> Result<String> {
        Self::name_from_header(&self.macro_header(id)?)
    }

    fn stable_macro_data(&mut self, id: u16, header: &[u8]) -> Result<Vec<u8>> {
        let data = self.macro_data(id)?;
        ensure!(
            self.macro_header(id)? == header,
            "Macro changed while reading"
        );
        Ok(data)
    }

    // A live button can temporarily hide a reference to an onboard macro.
    // Its number may be reused before we restore the original binding.
    pub(crate) fn macro_stamp(&mut self, id: u16) -> Result<MacroStamp> {
        let header = self.macro_header(id)?;
        let data = self.stable_macro_data(id, &header)?;
        stamp(&header, &data)
    }

    pub(crate) fn matches_macro_stamp(&mut self, id: u16, expected: MacroStamp) -> Result<bool> {
        use ring::digest::{Context, SHA256};
        let header = self.macro_header(id)?;
        if header_digest(&header)? != expected.header || self.macro_size(id)? != expected.size {
            return Ok(false);
        }
        let mut hash = Context::new(&SHA256);
        hash.update(&header);
        self.macro_chunks(id, expected.size, |chunk| hash.update(chunk))?;
        ensure!(
            self.macro_header(id)? == header,
            "Macro changed while reading"
        );
        Ok(hash.finish().as_ref() == expected.digest)
    }

    pub(super) fn matching_macro(&mut self, id: u16, seq: &Sequence) -> Result<Option<MacroStamp>> {
        self.verify()?;
        self.macro_candidate(id)?.matching_stamp(seq)
    }

    // Catalog routes verify their own inventory. A keyboard has no mouse
    // sensor to check, but uses the same macro header and event encoding.
    pub(crate) fn macro_candidate(&mut self, id: u16) -> Result<MacroCandidate<'_>> {
        let header = self.macro_header(id)?;
        let name = Self::name_from_header(&header)?;
        Ok(MacroCandidate {
            link: self,
            id,
            header,
            name,
        })
    }

    fn name_from_header(head: &[u8]) -> Result<String> {
        let text = head[20..head.len().min(120)]
            .split(|x| *x == 0)
            .next()
            .unwrap_or_default();
        let name = std::str::from_utf8(text).context("Invalid onboard name")?;
        ensure!(!name.trim().is_empty(), "Missing onboard name");
        Ok(name.to_string())
    }
    pub fn read_macro(&mut self, id: u16) -> Result<Sequence> {
        self.verify()?;
        self.read_macro_body(id)
    }
    // The caller must already have verified its own transport and inventory.
    pub(crate) fn read_macro_body(&mut self, id: u16) -> Result<Sequence> {
        let name = self
            .macro_name(id)
            .unwrap_or_else(|_| format!("Onboard slot {id}"));
        Sequence::decode(name, &self.macro_data(id)?)
    }
    pub fn upload(&mut self, seq: &Sequence) -> Result<u16> {
        self.verify()?;
        let slot = self.slot()?;
        Ok(self.upload_batch(&[seq], slot, None, None)?[0].0)
    }

    // Plan every allocation before writing. Recheck flash usage and the active
    // profile just before each allocation, but scan the six button maps once.
    pub(super) fn upload_batch(
        &mut self,
        seqs: &[&Sequence],
        slot: u8,
        owner: Option<&Slot>,
        reviewed: Option<&[u16]>,
    ) -> Result<Vec<(u16, MacroStamp)>> {
        if seqs.is_empty() {
            return Ok(Vec::new());
        }
        let payloads = seqs
            .iter()
            .map(|seq| seq.encode_and_count())
            .collect::<Result<Vec<_>>>()?;
        let mut required: usize = payloads.iter().map(|(data, _)| space_for(data)).sum();
        let space = self.flash_space()?;
        let limit = space.limit;
        space.require(required)?;
        let mut existing = self.macro_ids()?.into_iter().collect::<BTreeSet<_>>();
        // A copy may have appeared while matching names and events. Keep
        // device order for discovery, but compare only occupied IDs here.
        if let Some(ids) = reviewed {
            ensure!(
                ids.iter().copied().collect::<BTreeSet<_>>() == existing,
                "Onboard macro slots changed. Refresh before uploading"
            );
        }
        ensure!(
            existing.len() + seqs.len() <= MAX_MACROS.min(usize::from(limit)),
            "Not enough free macro slots"
        );
        let reserved = self.reserved_macro_ids()?;
        let planned = (1..=limit)
            .filter(|id| !existing.contains(id) && !reserved.contains(id))
            .take(seqs.len())
            .collect::<Vec<_>>();
        ensure!(
            planned.len() == seqs.len(),
            "Not enough unassigned macro slots. Check saved button assignments"
        );
        let mut uploaded = Vec::with_capacity(planned.len());
        for ((&seq, (data, count)), id) in seqs.iter().zip(&payloads).zip(planned) {
            self.verify()?;
            let current = self.flash_space()?;
            ensure!(
                limit == current.limit && current.available >= required,
                "Macro memory changed. Refresh before uploading"
            );
            if let Some(key) = owner {
                self.verify_mouse_key(key)?;
            }
            // Named profile reads span multiple reports. Validate the free
            // ID after those reads, then confirm the active selector.
            ensure!(
                self.macro_ids()?.into_iter().collect::<BTreeSet<_>>() == existing,
                "Onboard macro slots changed. Refresh before uploading"
            );
            ensure!(self.slot()? == slot, "Profile changed before macro upload");
            uploaded.push((id, self.upload_into(id, seq, data, *count)?));
            existing.insert(id);
            required -= space_for(data);
        }
        Ok(uploaded)
    }

    pub(crate) fn upload_into(
        &mut self,
        id: u16,
        seq: &Sequence,
        data: &[u8],
        event_count: usize,
    ) -> Result<MacroStamp> {
        let mut header = [0u8; 250];
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        header[..16].copy_from_slice(&nonce.to_le_bytes());
        header[16..20].copy_from_slice(&(event_count as u32).to_le_bytes());
        header[20..20 + seq.name.len()].copy_from_slice(seq.name.as_bytes());
        let mut allocate = id.to_be_bytes().to_vec();
        allocate.extend((data.len() as u32).to_be_bytes());
        // A timeout does not prove the mouse ignored the request. Never
        // repeat a SET or delete an allocation without our metadata.
        cmd::MACRO_SIZE.write(self, 6, &allocate).with_context(|| {
            format!("Allocation of macro slot {id} was not confirmed. Inspect the mouse library")
        })?;
        let mut attempted_header = 0;
        let mut acknowledged = 0;
        let mut attempted = 0;
        let result = (|| -> Result<MacroStamp> {
            for (op, src) in [(cmd::MACRO_HEADER, &header[..]), (cmd::MACRO_DATA, data)] {
                for (i, chunk) in src.chunks(64).enumerate() {
                    let mut buf = id.to_be_bytes().to_vec();
                    if op == cmd::MACRO_HEADER {
                        buf.extend(((i * 64) as u16).to_be_bytes());
                        buf.extend(250u16.to_be_bytes())
                    } else {
                        buf.extend(((i * 64) as u32).to_be_bytes());
                        buf.push(chunk.len() as u8);
                    }
                    buf.extend(chunk);
                    // A matching page from another writer cannot extend our
                    // prefix after a local block or a device refusal.
                    op.write_tracked(self, &buf, || {
                        if op == cmd::MACRO_HEADER {
                            attempted_header += chunk.len();
                        } else {
                            attempted = acknowledged + chunk.len();
                        }
                    })?;
                    if op == cmd::MACRO_DATA {
                        acknowledged += chunk.len();
                    }
                }
            }
            ensure!(self.macro_data(id)? == data, "Flash verification failed");
            let actual_header = self.macro_header(id)?;
            ensure!(
                actual_header == header[..actual_header.len()],
                "Onboard metadata verification failed"
            );
            stamp(&actual_header, data)
        })();
        let error = match result {
            Ok(verified) => return Ok(verified),
            Err(error) => error,
        };
        // Deletion recovery requires the dedicated route's full inventory
        // and strict layer checks. Never issue an erase on a catalog route.
        if crate::catalog::onboard::spec(self.pid).is_some() {
            return Err(error.context(format!(
                "Macro slot {id} may be incomplete. Its contents have been preserved."
            )));
        }
        match self.recover_upload(
            id,
            &header[..attempted_header],
            data,
            acknowledged,
            attempted,
        ) {
            Ok(Recovery::Verified(verified)) => Ok(verified),
            Ok(Recovery::Removed) => Err(error.context(format!(
                "Upload failed. Removed the incomplete macro in slot {id}"
            ))),
            Err(detail) => Err(error.context(format!(
                "Inspect macro slot {id} before retrying. Recovery stopped. {detail:#}"
            ))),
        }
    }

    fn recover_upload(
        &mut self,
        id: u16,
        header: &[u8],
        data: &[u8],
        acknowledged: usize,
        attempted: usize,
    ) -> Result<Recovery> {
        self.verify()?;
        ensure!(self.macro_ids()?.contains(&id), "Slot no longer listed");
        // A lost acknowledgement on the last chunk or a transient GET
        // failure can leave a complete, usable macro. Verify the raw marker,
        // event count and name, including any second page of the name.
        let actual = self.macro_data(id)?;
        let metadata = self.macro_header(id)?;
        ensure!(header.starts_with(&metadata), "Upload metadata changed");
        if actual == data {
            ensure!(attempted == data.len(), "Unexpected macro contents");
            return Ok(Recovery::Verified(stamp(&metadata, &actual)?));
        }

        // A timed-out write can already be on the device. Only the single
        // in-flight chunk may extend the confirmed prefix, and only in full.
        // Never infer erased bytes from unknown filler or a torn data page.
        ensure!(
            actual.len() == data.len()
                && [acknowledged, attempted].into_iter().any(|end| {
                    actual[..end] == data[..end] && actual[end..].iter().all(|&b| b == 0)
                }),
            "Unexpected macro contents"
        );
        let slot = self.slot()?;
        ensure!(
            self.reference_count(id)? == 0,
            "A button references this macro"
        );

        // The button scan may take several seconds. Re-check identity,
        // contents and ownership immediately before the single delete.
        self.verify()?;
        ensure!(self.slot()? == slot, "Profile changed");
        ensure!(self.macro_ids()?.contains(&id), "Slot no longer listed");
        ensure!(
            self.macro_data(id)? == actual && self.macro_header(id)? == metadata,
            "Upload changed during recovery"
        );
        self.erase_macro(id)?;
        Ok(Recovery::Removed)
    }

    fn all_buttons(&mut self) -> Result<Vec<u8>> {
        let model = route(self.pid).model;
        let keys = self.keys()?;
        let expected =
            model.buttons.len() + model.plates.iter().map(|p| usize::from(p.1)).sum::<usize>();
        ensure!(
            keys.len() == expected
                && keys
                    .iter()
                    .enumerate()
                    .all(|(i, &k)| model.has_key(k) && !keys[..i].contains(&k)),
            "Cannot verify every button and side plate"
        );
        Ok(keys)
    }

    /// Collect the union of every macro ID seen, including IDs absent from
    /// the macro list. V3 replies can echo the *last written* layer or length,
    /// so rely on the command and ID, not on an editor round-trip. Both
    /// requested layers must still stabilize. Never reuse this permissive
    /// scan as evidence that an automatic deletion is safe.
    pub fn reserved_macro_ids(&mut self) -> Result<BTreeSet<u16>> {
        Ok(self.macro_references()?.into_keys().collect())
    }

    fn macro_references(&mut self) -> Result<BTreeMap<u16, BTreeSet<u8>>> {
        self.verify()?;
        let active = self.slot()?;
        let keys = self.all_buttons()?;
        let mut reserved = BTreeMap::<u16, BTreeSet<u8>>::new();
        for slot in 0..=5 {
            let mut pending = BTreeMap::new();
            for pass in 0..4 {
                // Read a whole layer before the other, reversing the order
                // on the second pass. Retry only the inconsistent assignments.
                let layers = if pass % 2 == 0 { [0, 256] } else { [256, 0] };
                for layer in layers {
                    for &button in &keys {
                        let key = u16::from(button) + layer;
                        if pass > 0 && !pending.contains_key(&key) {
                            continue;
                        }
                        let report = self.key_sample(slot, key, false)?;
                        let kind = ActionKind::from_report(&report).with_context(|| {
                            format!(
                                "Unknown action 0x{:02X} in {}. This assignment could use a macro slot that appears free. Review the assignment before uploading.",
                                report[0], assignment_location(route(self.pid).model, slot, key)
                            )
                        })?;
                        if kind.is_macro() {
                            let id = word(&report, 2)?;
                            ensure!(id != 0, "Invalid macro slot on button {button}");
                            reserved.entry(id).or_default().insert(slot);
                        }
                        if pending.insert(key, report) == Some(report) {
                            pending.remove(&key);
                        }
                    }
                }
                if pending.is_empty() {
                    break;
                }
            }
            ensure!(
                pending.is_empty(),
                "Inconsistent button reads in profile {slot}"
            );
        }
        self.verify()?;
        ensure!(
            self.slot()? == active && self.keys()? == keys,
            "Profile or buttons changed during the macro scan"
        );
        Ok(reserved)
    }

    fn reference_count(&mut self, id: u16) -> Result<usize> {
        let active = self.slot()?;
        let keys = self.all_buttons()?;
        let mut count = 0;
        // Deleting a macro can leave a binding to its numeric slot. Check
        // the live layer pair and all five saved profiles, even for a new ID.
        for slot in 0..=5 {
            for &key in &keys {
                for layer in [0, 256] {
                    let report = self.read_key(slot, u16::from(key) + layer, true)?;
                    let assignment =
                        Binding::from_report(&report).context("Unrecognized button assignment")?;
                    // Cleanup requires an exact match including the payload
                    // length. An approximate editor interpretation is unsafe.
                    ensure!(
                        assignment.encode()? == report,
                        "Unexpected assignment length"
                    );
                    if assignment.kind.is_macro() && assignment.value == id {
                        count += 1;
                    }
                }
            }
        }
        ensure!(
            self.slot()? == active && self.keys()? == keys,
            "Profile or buttons changed during the macro scan"
        );
        Ok(count)
    }

    pub fn prepare_delete(&mut self, id: u16) -> Result<DeleteTicket> {
        self.verify()?;
        // Some firmware never echoes a trustworthy layer. The UI warns about
        // unknown references, and still requires explicit confirmation.
        let references = self.reference_count(id).ok();
        self.delete_identity(id, references)
    }

    fn delete_identity(&mut self, id: u16, references: Option<usize>) -> Result<DeleteTicket> {
        self.verify()?;
        ensure!(self.macro_ids()?.contains(&id), "Macro not found");
        let header = self.macro_header(id)?;
        let name = Self::name_from_header(&header).unwrap_or_else(|_| format!("Onboard slot {id}"));
        let data = self.macro_data(id)?;
        self.verify()?;
        ensure!(
            self.macro_header(id)? == header,
            "Macro changed while reading"
        );
        Ok(DeleteTicket {
            id,
            name,
            references,
            route: self.pid,
            header,
            data,
        })
    }

    pub fn delete_macro(&mut self, ticket: &DeleteTicket) -> Result<()> {
        ensure!(ticket.route == self.pid, "Mouse connection changed");
        // A newly assigned button does not change the macro's bytes. Recheck
        // the reference count shown to the user before comparing its contents.
        // Firmware that cannot supply a count gets a separate explicit warning.
        if let Some(count) = ticket.references {
            self.verify()?;
            ensure!(
                self.reference_count(ticket.id).ok() == Some(count),
                "Button assignments changed or could not be verified. Review the macro again before deleting"
            );
        }
        ensure!(
            self.delete_identity(ticket.id, ticket.references)? == *ticket,
            "The macro changed after confirmation. Refresh the mouse before deleting"
        );
        self.erase_macro(ticket.id)
    }

    fn erase_macro(&mut self, id: u16) -> Result<()> {
        cmd::ERASE_MACRO.write(self, 2, &id.to_be_bytes())?;
        self.confirm(|l| Ok(!l.macro_ids()?.contains(&id)), "Delete macro")
    }
}
