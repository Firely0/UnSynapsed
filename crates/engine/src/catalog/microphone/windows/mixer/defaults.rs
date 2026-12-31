//! Assign the normal playback or capture roles. Never write the communications
//! role. Some systems move Console with Multimedia and others keep it separate.
use super::*;
use crate::catalog::levels::outputs::routing::Roles;
use windows_sys::Win32::Media::Audio::{eConsole, eMultimedia};

const ROLES: [i32; 2] = [eMultimedia, eConsole];
const CHANGED: &str = "Default audio device changed.";
const UNCONFIRMED: &str = "Windows did not confirm that audio device.";

trait Defaults {
    fn read(&self, role: i32) -> Result<String>;
    fn write(&self, role: i32, device: &str) -> Result<()>;
}

struct Windows<'a> {
    flow: Flow,
    devices: &'a Com<Enumerator>,
    policy: Com<Policy>,
}

impl Defaults for Windows<'_> {
    fn read(&self, role: i32) -> Result<String> {
        endpoint_default(self.flow, self.devices, role)
    }
    fn write(&self, role: i32, device: &str) -> Result<()> {
        let id = device.encode_utf16().chain([0]).collect::<Vec<_>>();
        // SAFETY: SetDefaultEndpoint is method 11 after IUnknown. Both
        // the COM owner and the NUL-terminated device ID outlive the call.
        unsafe {
            check(
                (self.policy.vtable().methods.set_default)(self.policy.raw(), id.as_ptr(), role),
                "Default audio device",
            )
        }
    }
}

#[derive(Default)]
pub(in crate::catalog) struct DefaultChange {
    // Indexed by ROLES, not the Windows numeric role value.
    owned: [bool; 2],
}

pub(in crate::catalog) fn switch_roles(
    flow: Flow,
    current: &str,
    target: &str,
    roles: Roles,
    before_write: impl Fn() -> Result<()>,
) -> Result<DefaultChange> {
    let (active, devices) = endpoints(flow)?;
    ensure!(
        active == current && available(&devices, target),
        "Audio devices changed."
    );
    let (_apartment, devices) = enumerator()?;
    let api = Windows {
        flow,
        devices: &devices,
        policy: policy_client()?,
    };
    change(&api, current, target, roles, before_write)
}

fn available(devices: &[(String, String, Option<u16>)], device: &str) -> bool {
    !device.is_empty()
        && !device.contains('\0')
        && devices.iter().filter(|d| d.0 == device).count() == 1
}

// A separate role can already point at the temporary source. After moving
// Multimedia there, the two roles look linked. Some policies then move both
// on restore. Put the other role back only on that exact side effect.
fn move_role(
    api: &impl Defaults,
    role: i32,
    current: &str,
    target: &str,
    paired: bool,
    before_write: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let other = if role == eMultimedia {
        eConsole
    } else {
        eMultimedia
    };
    let keep = if paired { None } else { Some(api.read(other)?) };
    ensure!(api.read(role)? == current, CHANGED);
    before_write()?;
    let result = api.write(role, target);
    if let Some(independent) = keep
        && independent != target
        && api.read(other)? == target
    {
        api.write(other, &independent)?;
        ensure!(api.read(other)? == independent, UNCONFIRMED);
    }
    result?;
    ensure!(api.read(role)? == target, UNCONFIRMED);
    Ok(())
}

fn change(
    api: &impl Defaults,
    current: &str,
    target: &str,
    roles: Roles,
    before_write: impl Fn() -> Result<()>,
) -> Result<DefaultChange> {
    let mut changed = DefaultChange::default();
    if current == target {
        return Ok(changed);
    }
    let together = roles == Roles::FollowLinked && api.read(eConsole)? == current;
    ensure!(api.read(eMultimedia)? == current, CHANGED);
    let result = (|| {
        // A failed setter may have changed both roles. Only arm rollback
        // after the final guard, or it could undo a manual selection.
        move_role(api, eMultimedia, current, target, together, || {
            before_write()?;
            changed.owned = [true, together];
            Ok(())
        })?;
        if together {
            let console = api.read(eConsole)?;
            if console == current {
                changed.owned[1] = false;
                move_role(api, eConsole, current, target, true, || {
                    before_write()?;
                    changed.owned[1] = true;
                    Ok(())
                })?;
            } else if console != target {
                // A user independently switched Console during the request.
                changed.owned[1] = false;
            }
        }
        ensure!(api.read(eMultimedia)? == target, UNCONFIRMED);
        Ok(())
    })();
    if let Err(error) = result {
        changed.undo(api, target, current).with_context(|| {
            crate::catalog::levels::surround::system::RestoreError::rollback(&error)
        })?;
        return Err(error);
    }
    Ok(changed)
}

impl DefaultChange {
    pub(super) fn roles(&self) -> Roles {
        if self.owned[1] {
            Roles::FollowLinked
        } else {
            Roles::PrimaryOnly
        }
    }

    pub(in crate::catalog) fn active(&self) -> bool {
        self.owned.iter().any(|&v| v)
    }

    /// Once the user changed a role, do not reclaim it on a later poll.
    pub(in crate::catalog) fn observe(&mut self, current: &str, source: &str) -> Result<()> {
        self.owned[0] &= current == source;
        if self.owned[1] {
            let (_apartment, devices) = enumerator()?;
            self.owned[1] = endpoint_default(Flow::Playback, &devices, eConsole)? == source;
        }
        Ok(())
    }

    pub(in crate::catalog) fn restore(&mut self, source: &str, old: &str) -> Result<()> {
        if !self.active() {
            return Ok(());
        }
        let (current, devices) = endpoints(Flow::Playback)?;
        self.observe(&current, source)?;
        if self.active() {
            ensure!(available(&devices, old), "Speaker disconnected");
            let (_apartment, devices) = enumerator()?;
            self.undo(
                &Windows {
                    flow: Flow::Playback,
                    devices: &devices,
                    policy: policy_client()?,
                },
                source,
                old,
            )?;
        }
        Ok(())
    }

    fn undo(&mut self, api: &impl Defaults, source: &str, old: &str) -> Result<()> {
        // A failed role must not prevent restoring the other. Check each
        // immediately before writing, including when the first write moves
        // both defaults. A manual change to any third device wins.
        let mut confirmed = true;
        for (i, role) in ROLES.into_iter().enumerate() {
            let paired = self.owned[1 - i];
            let owned = &mut self.owned[i];
            if !*owned {
                continue;
            }
            if let Ok(active) = api.read(role) {
                if active != source {
                    *owned = false;
                    continue;
                }
                // Stop can cancel a forward write, never the undo it requires.
                let result = move_role(api, role, source, old, paired, || Ok(()));
                *owned = !api.read(role).is_ok_and(|actual| actual == old);
                confirmed &= result.is_ok();
            }
        }
        ensure!(confirmed && !self.active(), UNCONFIRMED);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Mock {
        console: RefCell<String>,
        multimedia: RefCell<String>,
        linked: bool,
        writes: Cell<usize>,
        fail_after: usize,
    }
    impl Mock {
        fn value(&self, role: i32) -> &RefCell<String> {
            assert!(ROLES.contains(&role));
            if role == eConsole {
                &self.console
            } else {
                &self.multimedia
            }
        }
        fn outputs(&self) -> (String, String) {
            (
                self.read(eMultimedia).unwrap(),
                self.read(eConsole).unwrap(),
            )
        }
    }
    impl Defaults for Mock {
        fn read(&self, role: i32) -> Result<String> {
            Ok(self.value(role).borrow().clone())
        }
        fn write(&self, role: i32, device: &str) -> Result<()> {
            let linked = self.linked && role == eMultimedia && self.console == self.multimedia;
            *self.value(role).borrow_mut() = device.into();
            if linked {
                *self.console.borrow_mut() = device.into();
            }
            self.writes.set(self.writes.get() + 1);
            ensure!(self.fail_after != self.writes.get(), "failed after set");
            Ok(())
        }
    }
    #[test]
    fn default_roles_restore_only_the_roles_we_changed() {
        for linked in [false, true] {
            for console in ["old", "source", "independent"] {
                let api = Mock {
                    console: RefCell::new(console.into()),
                    multimedia: RefCell::new("old".into()),
                    linked,
                    ..Mock::default()
                };
                let before = api.outputs();
                let mut moved =
                    change(&api, "old", "source", Roles::FollowLinked, || Ok(())).unwrap();
                assert!(moved.active());
                assert_eq!(api.outputs().0, "source");
                assert_eq!(moved.owned, [true, console == "old"]);
                assert_eq!(
                    api.writes.get(),
                    if linked || console != "old" { 1 } else { 2 }
                );
                moved.undo(&api, "source", "old").unwrap();
                assert_eq!(api.outputs(), before);
                assert!(!moved.active());
            }
        }
    }
    #[test]
    fn temporary_switch_to_the_existing_console_does_not_claim_it_on_return() {
        for linked in [false, true] {
            let api = Mock {
                multimedia: RefCell::new("speakers".into()),
                console: RefCell::new("headset".into()),
                linked,
                ..Mock::default()
            };
            let before = api.outputs();
            let initial =
                change(&api, "speakers", "headset", Roles::FollowLinked, || Ok(())).unwrap();
            assert_eq!(initial.roles(), Roles::PrimaryOnly);
            // Windows now reports both roles on the headset. Keep the
            // independent one even on systems that move both together.
            let next = change(&api, "headset", "third", initial.roles(), || Ok(())).unwrap();
            assert_eq!(api.outputs(), ("third".into(), "headset".into()));
            change(&api, "third", "speakers", next.roles(), || Ok(())).unwrap();
            assert_eq!(api.outputs(), before);
        }
    }

    #[test]
    fn failures_after_a_write_roll_back_both_roles() {
        for (linked, fail_after) in [(true, 1), (false, 1), (false, 2)] {
            let api = Mock {
                console: RefCell::new("old".into()),
                multimedia: RefCell::new("old".into()),
                linked,
                fail_after,
                ..Mock::default()
            };
            let before = api.outputs();
            assert!(change(&api, "stale", "source", Roles::FollowLinked, || Ok(())).is_err());
            assert_eq!(api.writes.get(), 0);
            assert!(change(&api, "old", "source", Roles::FollowLinked, || Ok(())).is_err());
            assert_eq!(api.outputs(), before);
        }
    }
    #[test]
    fn cancellation_guards_each_forward_write_but_never_blocks_restoration() {
        for stop_after in [0, 1] {
            let api = Mock {
                console: RefCell::new("old".into()),
                multimedia: RefCell::new("old".into()),
                ..Mock::default()
            };
            let before = api.outputs();
            let result = change(&api, "old", "source", Roles::FollowLinked, || {
                ensure!(api.writes.get() < stop_after, "cancelled");
                Ok(())
            });
            assert!(result.is_err_and(|e| e.to_string() == "cancelled"));
            assert_eq!(api.outputs(), before);
            assert_eq!(api.writes.get(), 2 * stop_after);
        }
    }
    #[test]
    fn cancellation_cannot_hide_an_unconfirmed_rollback() {
        let api = Mock {
            console: RefCell::new("old".into()),
            multimedia: RefCell::new("old".into()),
            fail_after: 2,
            ..Mock::default()
        };
        let result = change(&api, "old", "source", Roles::FollowLinked, || {
            ensure!(api.writes.get() == 0, "cancelled");
            Ok(())
        });
        assert!(
            result.is_err_and(|e| {
                e.is::<crate::catalog::levels::surround::system::RestoreError>()
            })
        );
        assert_eq!(api.writes.get(), 2);
    }
    #[test]
    fn a_manual_switch_during_preflight_never_arms_rollback() {
        struct Concurrent {
            api: Mock,
            target_role: i32,
            reads: Cell<usize>,
        }
        impl Defaults for Concurrent {
            fn read(&self, role: i32) -> Result<String> {
                if role == self.target_role {
                    self.reads.set(self.reads.get() + 1);
                    let final_guard = if role == eConsole { 3 } else { 2 };
                    if self.reads.get() == final_guard {
                        *self.api.value(role).borrow_mut() = "source".into();
                    }
                }
                self.api.read(role)
            }
            fn write(&self, role: i32, device: &str) -> Result<()> {
                self.api.write(role, device)
            }
        }
        for target_role in ROLES {
            let concurrent = Concurrent {
                api: Mock {
                    console: RefCell::new("old".into()),
                    multimedia: RefCell::new("old".into()),
                    ..Mock::default()
                },
                target_role,
                reads: Cell::new(0),
            };
            assert!(change(&concurrent, "old", "source", Roles::FollowLinked, || Ok(())).is_err());
            let api = concurrent.api;
            assert_eq!(api.read(target_role).unwrap(), "source");
            // Only Multimedia can have been attempted (then restored).
            assert_eq!(
                api.writes.get(),
                if target_role == eConsole { 2 } else { 0 }
            );
        }
    }
    #[test]
    fn independent_manual_switch_wins_in_either_direction() {
        for (manual, other) in [(eMultimedia, eConsole), (eConsole, eMultimedia)] {
            let api = Mock {
                console: RefCell::new("old".into()),
                multimedia: RefCell::new("old".into()),
                ..Mock::default()
            };
            let mut moved = change(&api, "old", "source", Roles::FollowLinked, || Ok(())).unwrap();
            *api.value(manual).borrow_mut() = "new".into();
            moved.undo(&api, "source", "old").unwrap();
            assert_eq!(api.read(manual).unwrap(), "new");
            assert_eq!(api.read(other).unwrap(), "old");
            assert_eq!(api.writes.get(), 3);
        }
    }
}
