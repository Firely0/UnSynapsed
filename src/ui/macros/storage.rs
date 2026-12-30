//! On-demand capacity and references. A snapshot never approves a write
//! or a deletion, even when a macro has no observed assignments.
use super::*;
use crate::{
    catalog::PRODUCTS,
    device::{MacroMemory, MacroStorage},
    ui::games::{Source, device_name},
};

#[derive(Copy, Clone, PartialEq, Eq)]
pub(in crate::ui) struct Request {
    pid: u16,
    source: Source,
}

fn label(pid: u16) -> String {
    let model = if matches!(pid, WIRED | DONGLE | DOCK) {
        WIRED
    } else {
        pid
    };
    format!("{} · {pid:04X}", device_name(model))
}

impl App {
    pub(super) fn storage_request(&self, pid: u16) -> Option<Request> {
        if self.hardware.inventory_failed()
            || !MacroStorage::supported(pid)
            || self
                .hardware
                .connected
                .iter()
                .filter(|&&id| id == pid)
                .count()
                != 1
        {
            return None;
        }
        let model = if matches!(pid, WIRED | DONGLE | DOCK) {
            if !self.online || self.pid != pid {
                return None;
            }
            WIRED
        } else {
            PRODUCTS.get(&pid)?.model
        };
        let source = Source::capture(self, model, pid);
        source.confirmed_usb().then_some(Request { pid, source })
    }

    pub(super) fn storage_controls(&mut self, ui: &mut Ui) {
        let mut selected = None;
        ScrollArea::vertical()
            .id_salt("macro-storage-devices")
            .max_height(120.)
            .show(ui, |ui| {
                for request in self.hardware.connected.iter().filter_map(|&pid| self.storage_request(pid)) {
                    let text = trf!("Check macro storage · {0}", label(request.pid));
                    if ui.add_enabled(self.pending.is_none(), Button::new(text).wrap())
                        .on_hover_text(tr("Checking onboard macros and button assignments. Scanning all profiles can take a minute.")).clicked() {
                        selected = Some(request);
                    }
                }
            });
        if let Some(request) = selected {
            self.request_storage(request);
            ui.close();
        }
    }

    fn request_storage(&mut self, request: Request) {
        if self.pending.is_some() || self.storage_request(request.pid) != Some(request) {
            return;
        }
        self.send(Job::ReadMacroStorage(request.pid));
        if self.pending.is_some() {
            self.editor.storage = Some(request);
        }
    }

    pub(in crate::ui) fn macro_storage_read(
        &mut self,
        pid: u16,
        result: Result<Box<MacroStorage>, String>,
    ) {
        let Some(request) = self.editor.storage.take() else {
            return;
        };
        if Some(request) != self.storage_request(pid) {
            self.msg = "Device changed".into();
            self.info(self.msg.clone());
            return;
        }
        let report = match result {
            Ok(r) => r,
            Err(e) => {
                self.msg = e;
                self.info(self.msg.clone());
                return;
            }
        };
        self.msg = "Done".into();
        // Estimate a separate copy of the draft shown when the result opens.
        // A real profile save may instead reuse an existing verified copy.
        let bytes = if matches!(pid, WIRED | DONGLE | DOCK) {
            self.seq.encode_in(&self.library.macros)
        } else {
            self.seq
                .playable_on(pid, &self.library.macros)
                .and_then(|s| s.encode())
        };
        self.info(summary(
            pid,
            &report,
            bytes.ok().map(|b| MacroMemory::allocation(b.len())),
        ));
    }
}

fn summary(pid: u16, report: &MacroStorage, allocation: Option<usize>) -> String {
    let m = report.memory;
    let mut lines = vec![
        format!("{} · {}", tr("Onboard macros"), label(pid)),
        trf!("Available now · {0} bytes", m.available),
    ];
    if let Some(bytes) = m.recyclable {
        lines.push(trf!("Recyclable · {0} bytes", bytes));
        if bytes > 0 {
            lines.push(tr("Recyclable space does not count toward uploads. UnSynapsed never compacts macro storage.").into());
        }
    }
    if let Some(bytes) = allocation {
        lines.push(trf!(
            "New copy of current macro · {0} bytes including storage overhead",
            bytes
        ));
        if bytes > m.available {
            lines.push(tr("Not enough free macro memory").into());
        }
    }
    if let Some(free) = report.free_ids() {
        lines.push(trf!(
            "Stored macros · {0} · Free macro IDs · {1}",
            report.ids.len(),
            free
        ));
        if free == 0 {
            lines.push(tr("No safe unassigned macro slots").into());
        }
    }
    match &report.references {
        Ok(references) => {
            for (id, slots) in references {
                let slots = slots
                    .iter()
                    .map(|&slot| {
                        if slot == 0 {
                            tr("Live").to_string()
                        } else {
                            slot.to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut line = trf!("Macro ID {0} · referenced by profiles {1}", id, slots);
                if !report.ids.contains(id) {
                    line.push_str(" · ");
                    line.push_str(tr("Missing macro"));
                }
                lines.push(line);
            }
        }
        Err(e) => {
            lines.push(tr("Could not verify all onboard macros").into());
            lines.push(notice(e));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::units::Unit;
    use unsynapsed_engine::simulation::{dock, with_library_root};

    fn example() -> MacroStorage {
        MacroStorage {
            memory: MacroMemory {
                limit: 4,
                total: Some(8192),
                available: 512,
                recyclable: Some(2048),
            },
            ids: [1, 2].into(),
            references: Ok([(1, [0, 2].into()), (3, [5].into())].into()),
        }
    }

    #[test]
    fn summary_never_counts_recyclable_bytes_or_guesses_missing_references() {
        let mut report = example();
        let text = summary(WIRED, &report, Some(768));
        for key in [
            "Available now · 512 bytes",
            "Recyclable · 2048 bytes",
            "Not enough free macro memory",
            "Free macro IDs · 1",
            "Macro ID 1 · referenced by profiles Live, 2",
            "Macro ID 3 · referenced by profiles 5 · Missing macro",
        ] {
            assert!(text.contains(key), "{text}");
        }
        report.references = Err("Device changed".into());
        report.memory.recyclable = None;
        let text = summary(WIRED, &report, Some(512));
        assert!(text.contains("Device changed"));
        for key in [
            "Recyclable",
            "Free macro IDs",
            "Not enough free macro memory",
        ] {
            assert!(!text.contains(key), "{text}");
        }
    }

    #[test]
    fn confirmation_rechecks_the_macro_destination_before_submission() {
        for replaced in [true, false] {
            let mut app = App::workspace(&Context::default());
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            app.pid = WIRED;
            app.online = true;
            app.hardware.connected.push(WIRED);
            app.hardware
                .arrivals
                .insert(WIRED, Unit::new(WIRED, b"mouse", 1));
            app.hardware.inventory_current = true;
            let macro_copy = Sequence {
                name: "Tap".into(),
                steps: vec![Step::Down(4), Step::Up(4)],
            };
            app.confirm_macro_change(Job::Upload(macro_copy.clone(), None));
            if replaced {
                app.hardware
                    .arrivals
                    .insert(WIRED, Unit::new(WIRED, b"mouse", 2));
            }
            app.resolve_confirmation(true);
            assert!(app.confirmation.is_none());
            if replaced {
                assert!(app.pending.is_none());
                assert_eq!(
                    app.desk.message.as_deref(),
                    Some("The device or profile changed. Review it again.")
                );
            } else {
                let Some((id, Job::Upload(request, None), _)) = script.next_request() else {
                    panic!("expected the original mouse's scripted request")
                };
                assert_eq!(request, macro_copy);
                script.deliver(Some(id), Reply::Error("Simulated cancellation".into()));
                app.replies();
            }
            assert!(app.pending.is_none() && script.next_request().is_none());
        }
    }

    #[test]
    fn a_late_onboard_macro_read_cannot_replace_the_new_editors_draft() {
        for replaced in [true, false] {
            let mut app = App::workspace(&Context::default());
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            app.online = true;
            app.pid = WIRED;
            app.hardware.connected.push(WIRED);
            app.hardware
                .arrivals
                .insert(WIRED, Unit::new(WIRED, b"mouse", 1));
            app.hardware.inventory_current = true;
            app.send(Job::Import(7));
            let Some((id, Job::Import(7), _)) = script.next_request() else {
                panic!("expected a scripted macro read")
            };
            assert!(app.editor.loading);
            let previous = Sequence {
                name: "Earlier mouse".into(),
                steps: vec![Step::Down(4), Step::Up(4)],
            };
            let draft = Sequence {
                name: "Current draft".into(),
                steps: vec![Step::Delay(40)],
            };
            if replaced {
                app.hardware
                    .arrivals
                    .insert(WIRED, Unit::new(WIRED, b"mouse", 2));
                app.seq = draft.clone();
                app.msg = "Replacement editor".into();
            }
            script.deliver(Some(id), Reply::Imported(7, previous.clone()));
            app.replies();
            assert!(!app.editor.loading);
            assert!(app.pending.is_none() && script.next_request().is_none());
            if replaced {
                assert_eq!(app.seq, draft);
                assert_eq!(app.editor.onboard, None);
                assert_eq!(app.msg, "Replacement editor");
            } else {
                assert_eq!(app.seq, previous);
                assert_eq!(app.editor.onboard, Some(7));
            }
        }
    }

    #[test]
    fn one_explicit_check_pins_the_usb_unit_and_receiver_child_without_saving() {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            for (pid, replug) in [
                (0x0228, false),
                (0x02b3, true),
                (0x00a7, false),
                (WIRED, true),
                (DOCK, true),
            ] {
                let mut app = App::workspace(&Context::default());
                app.test_desktop(&dir);
                let (worker, script) = Worker::scripted();
                app.worker = worker;
                app.online = matches!(pid, WIRED | DOCK);
                if app.online {
                    app.pid = pid;
                    app.snap.slot = 1;
                }
                let library = app.library.clone();
                let unit = Unit::new(pid, b"storage", 1);
                app.hardware.arrivals.insert(pid, unit);
                app.hardware.connected = vec![pid, pid];
                assert!(app.storage_request(pid).is_none());
                app.hardware.connected = vec![pid];
                let inventory = |data| crate::pairing::Inventory::read(&mut dock(data)).unwrap();
                if pid == DOCK {
                    assert!(app.storage_request(pid).is_none());
                    app.hardware
                        .receiver_slots
                        .insert(DOCK, inventory([2, 1, 0, DONGLE as u8, 0, 255, 255]));
                }
                assert!(script.next_request().is_none());
                let request = app.storage_request(pid).unwrap();
                app.request_storage(request);
                app.request_storage(request);
                let Some((id, Job::ReadMacroStorage(target), arrival)) = script.next_request()
                else {
                    panic!("Missing storage check on {pid:04X}")
                };
                assert_eq!((target, arrival), (pid, Some(unit)));
                if pid == DOCK {
                    app.hardware
                        .receiver_slots
                        .insert(DOCK, inventory([2, 0, 255, 255, 1, 0, DONGLE as u8]));
                } else if replug {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"storage", 2));
                }
                script.deliver(Some(id), Reply::MacroStorage(pid, Ok(Box::new(example()))));
                app.replies();
                assert!(app.editor.storage.is_none() && app.pending.is_none());
                let text = app.desk.message.as_deref().unwrap();
                if replug {
                    assert_eq!(text, "Device changed");
                } else {
                    assert!(text.contains("Available now · 512 bytes"), "{text}");
                }
                assert_eq!(app.library, library);
                assert!(script.next_request().is_none());
            }
        });
    }
}
