//! Optional Windows Volume Mixer route. Both known interfaces expose the
//! same WinRT vtable prefix. Fail closed for other versions or inconsistent
//! role pairs. Only expose per-app render operations, never a blanket reset.
//! ABI references: <https://github.com/File-New-Project/EarTrumpet/tree/master/EarTrumpet/Interop/MMDeviceAPI>
//! and <https://learn.microsoft.com/windows/win32/coreaudio/device-roles>
use super::{CHANGED, Key, outputs};
use anyhow::{Context, Result, ensure};
use std::ffi::c_void;
use windows::{
    Win32::{
        Media::Audio::{EDataFlow, ERole, eConsole, eMultimedia, eRender},
        System::WinRT::RoGetActivationFactory,
    },
    core::{HRESULT, HSTRING, IInspectable_Vtbl, Interface, Ref},
};

const CLASS: &str = "Windows.Media.Internal.AudioPolicyConfig";
const RENDER: &str = "#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
const PREFIX: &str = r"\\?\SWD#MMDEVAPI#";
const FAILED: &str = "Windows did not confirm the app output. Check Volume Mixer.";
const ROLES: [ERole; 2] = [eMultimedia, eConsole];
const CHECK_DEFAULT: &str = "Check that UnSynapsed uses System default in Windows Volume Mixer, or select the playback source in your player instead.";

#[repr(C)]
pub struct Table {
    base: IInspectable_Vtbl,
    other: [*const c_void; 19],
    set: unsafe extern "system" fn(*mut c_void, u32, EDataFlow, ERole, Ref<'_, HSTRING>) -> HRESULT,
    get: unsafe extern "system" fn(*mut c_void, u32, EDataFlow, ERole, *mut HSTRING) -> HRESULT,
}
windows_core::imp::define_interface!(Current, Table, 0xab3d4648_e242_459f_b02f_541c70306324);
windows_core::imp::define_interface!(Older, Table, 0x2a59116d_6c4f_45e0_a74f_707e3fef9258);

pub(super) enum Policy {
    Current(Current),
    Older(Older),
}
impl Policy {
    pub(super) fn local() -> Option<Self> {
        let class = HSTRING::from(CLASS);
        // SAFETY: called inside a WinRT worker apartment. Each activation
        // requests that precise interface, with no fallback to IUnknown.
        unsafe {
            RoGetActivationFactory(&class)
                .map(Self::Current)
                .or_else(|_| RoGetActivationFactory(&class).map(Self::Older))
                .ok()
        }
    }

    fn parts(&self) -> (*mut c_void, &Table) {
        match self {
            Self::Current(p) => (p.as_raw(), p.vtable()),
            Self::Older(p) => (p.as_raw(), p.vtable()),
        }
    }
    pub(super) fn selected(&self, pid: u32) -> Result<Option<Key>> {
        let first = self.read(pid, eMultimedia)?;
        ensure!(first == self.read(pid, eConsole)?, CHANGED);
        Ok(first.as_deref().map(outputs::key))
    }
    pub(super) fn change(&self, pid: u32, was: Option<Key>, target: Option<&str>) -> Result<()> {
        apply(self, pid, was, target)
    }
}

trait Preferences {
    fn read(&self, pid: u32, role: ERole) -> Result<Option<String>>;
    fn set(&self, pid: u32, role: ERole, id: Option<&str>) -> Result<()>;
}

// Windows can return an app-specific default instead of the system-wide
// endpoint. Never use such a read to decide whether to switch or restore
// global roles. Check only this process, with its render stream open.
// https://learn.microsoft.com/windows-hardware/drivers/audio/default-audio-endpoint-selection
pub(in crate::catalog::levels::surround) fn require_system_route() -> Result<()> {
    check_system_route(&Policy::local().context(CHECK_DEFAULT)?)
}

fn check_system_route(api: &impl Preferences) -> Result<()> {
    for role in ROLES {
        let preference = api.read(std::process::id(), role).context(CHECK_DEFAULT)?;
        ensure!(preference.is_none(), CHECK_DEFAULT);
    }
    Ok(())
}

fn unpack(name: &str) -> Result<Option<String>> {
    if name.is_empty() {
        return Ok(None);
    }
    let low = name.to_ascii_lowercase();
    let id = low
        .strip_prefix(&PREFIX.to_ascii_lowercase())
        .and_then(|n| n.strip_suffix(RENDER))
        .context(FAILED)?;
    ensure!(
        id.starts_with("{0.0.0.") && id.len() <= 256 && !id.contains(['#', '\0', '\\']),
        FAILED
    );
    // Preserve the endpoint ID's original spelling for hashing and rollback.
    Ok(Some(
        name[PREFIX.len()..name.len() - RENDER.len()].to_owned(),
    ))
}

impl Preferences for Policy {
    fn read(&self, pid: u32, role: ERole) -> Result<Option<String>> {
        let (this, table) = self.parts();
        let mut raw = HSTRING::new();
        // SAFETY: WinRT writes a new HSTRING into a zeroed owning slot.
        // The interface and returned string remain in this apartment.
        let hr = unsafe { (table.get)(this, pid, eRender, role, &mut raw) };
        hr.ok()?;
        unpack(&String::from_utf16(&raw)?)
    }
    fn set(&self, pid: u32, role: ERole, id: Option<&str>) -> Result<()> {
        let name = match id {
            Some(id) => HSTRING::from(format!("{PREFIX}{id}{RENDER}")),
            None => HSTRING::new(),
        };
        let (this, table) = self.parts();
        // SAFETY: the borrowed HSTRING remains alive through the synchronous
        // call. A null HSTRING clears only this app's one render role.
        unsafe {
            (table.set)(this, pid, eRender, role, (&name).into()).ok()?;
        }
        Ok(())
    }
}

fn apply(
    policy: &impl Preferences,
    pid: u32,
    expected: Option<Key>,
    target: Option<&str>,
) -> Result<()> {
    let original = policy.read(pid, eMultimedia)?;
    let old = original.as_deref();
    ensure!(
        old.map(outputs::key) == expected && policy.read(pid, eConsole)?.as_deref() == old,
        CHANGED
    );
    if target == old {
        return Ok(());
    }
    // A player assigned to the live app mic cable would be audible to
    // callers even though none of the system defaults changed. Keep the
    // target reserved through both role writes, verification and rollback.
    let _output = target
        .map(|id| outputs::reservation::app_output(outputs::key(id)))
        .transpose()?;
    let mut attempted = false;
    let outcome = (|| -> Result<()> {
        for role in ROLES {
            let actual = policy.read(pid, role)?;
            if attempted && actual.as_deref() == target {
                continue;
            }
            ensure!(actual.as_deref() == old, CHANGED);
            attempted = true;
            policy.set(pid, role, target)?;
        }
        for role in ROLES {
            ensure!(policy.read(pid, role)?.as_deref() == target, FAILED);
        }
        Ok(())
    })();
    if !attempted {
        return outcome;
    }
    if outcome.is_err() {
        // Leave concurrent manual switches untouched. Re-read each role
        // since writing one can also change the other on some Windows builds.
        for role in ROLES.into_iter().rev() {
            if policy.read(pid, role).is_ok_and(|v| v.as_deref() == target) {
                let _ = policy.set(pid, role, old);
            }
        }
        return Err(anyhow::anyhow!(FAILED));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    #[derive(Default)]
    struct Fake {
        outputs: RefCell<[Option<String>; 2]>,
        count: Cell<usize>,
        fail_after: Cell<usize>,
        manual: Cell<bool>,
        race: Cell<u8>,
    }
    impl Preferences for Fake {
        fn read(&self, _: u32, role: ERole) -> Result<Option<String>> {
            if self.race.get() > 0 {
                self.race.set(self.race.get() - 1);
                if self.race.get() == 0 {
                    self.outputs.borrow_mut()[1] = Some("test".into());
                }
            }
            Ok(self.outputs.borrow()[role.0 as usize].clone())
        }
        fn set(&self, _: u32, role: ERole, id: Option<&str>) -> Result<()> {
            self.count.set(self.count.get() + 1);
            if self.fail_after.get() == self.count.get() {
                if self.manual.get() {
                    self.outputs.borrow_mut()[1] = Some("manual".into());
                }
                anyhow::bail!("refused");
            }
            self.outputs.borrow_mut()[role.0 as usize] = id.map(str::to_owned);
            Ok(())
        }
    }

    #[test]
    fn a_staged_player_route_cannot_write_to_a_newly_active_mic_cable() -> Result<()> {
        use super::super::{Destination, OutputReserved};
        let id = "staged-player-call-cable";
        let key = outputs::key(id);
        let staged = Destination::Output(key);
        let policy = Fake::default();
        assert!(staged.blocked().is_none());
        let mic = outputs::reservation::capture(key)?;
        assert_eq!(staged.blocked(), Some(outputs::reservation::BUSY));
        let error = apply(&policy, 1, None, Some(id)).unwrap_err();
        assert!(error.is::<OutputReserved>());
        assert_eq!(error.to_string(), outputs::reservation::BUSY);
        assert_eq!(policy.count.get(), 0);
        assert_eq!(*policy.outputs.borrow(), [None, None]);

        let other = "staged-player-headphones";
        assert!(Destination::Output(outputs::key(other)).blocked().is_none());
        assert!(Destination::Default.blocked().is_none());
        apply(&policy, 1, None, Some(other))?;
        apply(&policy, 1, Some(outputs::key(other)), None)?;
        assert_eq!(policy.count.get(), 4);
        drop(mic);
        assert!(staged.blocked().is_none());
        apply(&policy, 1, None, Some(id))?;
        assert_eq!(*policy.outputs.borrow(), [Some(id.into()), Some(id.into())]);
        Ok(())
    }
    #[test]
    fn an_app_override_cannot_be_mistaken_for_the_global_default() {
        let p = Fake::default();
        check_system_route(&p).unwrap();
        for mask in 1..4 {
            *p.outputs.borrow_mut() =
                std::array::from_fn(|i| (mask & (1 << i) != 0).then(|| "manual".into()));
            assert!(check_system_route(&p).is_err());
        }
        assert_eq!(p.count.get(), 0);
    }

    #[test]
    fn unknown_and_capture_ids_do_not_turn_into_the_default() {
        let id = "{0.0.0.00000000}.{01234567-1234-1234-1234-123456789ABC}";
        assert_eq!(
            unpack(&format!("{PREFIX}{id}{RENDER}")).unwrap().as_deref(),
            Some(id)
        );
        assert_eq!(unpack("").unwrap(), None);
        for s in [
            id.to_owned(),
            format!("{PREFIX}{id}"),
            format!("{PREFIX}{{0.0.1.CAPTURE}}{RENDER}"),
            format!("{PREFIX}{id}#{{2eef81be-33fa-4800-9670-1cd474972c3f}}"),
        ] {
            assert!(unpack(&s).is_err());
        }
    }
    #[test]
    fn explicit_route_verifies_both_roles_and_refuses_a_stale_selection() {
        let p = Fake::default();
        apply(&p, 1, None, Some("test")).unwrap();
        assert_eq!(p.count.get(), 2);
        assert!(apply(&p, 1, None, Some("changed")).is_err());
        assert_eq!(p.count.get(), 2);
        apply(&p, 1, Some(outputs::key("test")), None).unwrap();
        assert_eq!(*p.outputs.borrow(), [None, None]);
        p.outputs.borrow_mut()[0] = Some("other".into());
        assert!(apply(&p, 1, None, Some("changed")).is_err());
        assert_eq!(p.count.get(), 4);
    }
    #[test]
    fn a_manual_switch_before_the_first_write_is_not_ours() {
        let p = Fake::default();
        p.race.set(3);
        assert!(apply(&p, 1, None, Some("test")).is_err());
        assert_eq!(*p.outputs.borrow(), [None, Some("test".into())]);
        assert_eq!(p.count.get(), 0);
    }
    #[test]
    fn a_partial_failure_rolls_back_only_our_own_route() {
        for manual in [false, true] {
            let p = Fake::default();
            p.fail_after.set(2);
            p.manual.set(manual);
            assert!(apply(&p, 1, None, Some("test")).is_err());
            assert_eq!(*p.outputs.borrow(), [None, manual.then(|| "manual".into())]);
        }
    }
}
