//! The indicator and keyboard shortcut policy are separate. The USB report
//! is a binary value. Only the local process monitor has a third mode.
pub mod hybrid;
use super::{Change, Control, Product, Readings, Session, Value, onboard};
use crate::product::{Preference, Preferences, preference_key};
use anyhow::{Context, Result, bail, ensure};
pub const CHOICES: [Value; 3] = [Value::Toggle(false), Value::Toggle(true), Value::GameOnly];
pub const FULLSCREEN: &str = "Fullscreen Applications";
pub fn automatic(value: Value) -> bool {
    matches!(value, Value::GameOnly | Value::FullscreenOnly)
}
pub const ONLY: &str = "Apply In-Game Only";
pub const TITLE: &str = "Gaming Mode";
pub fn control(p: &Product) -> Option<Control> {
    p.controls
        .iter()
        .copied()
        .find(|c| matches!(c, Control::BladeGame | Control::GameMode { .. }))
}
/// A missing native capability, not a failed read, permits host fallback.
pub fn software(p: &Product) -> bool {
    crate::game_keys::software_keyboard(p)
        && control(p).is_none()
        && !onboard::actuation::gaming::available(p.pid)
}
/// Read the actual device indicator, not the saved automatic-mode choice.
pub fn active_on(link: &mut crate::link::Link) -> Result<bool> {
    let product = super::PRODUCTS.get(&link.pid).context("Unknown keyboard")?;
    let c = control(product).context("No hardware Gaming Mode on this connection")?;
    match c.read(link)? {
        Value::Toggle(on) => Ok(on),
        _ => bail!("Unexpected Gaming Mode state"),
    }
}
/// The UI obtained this identity from the active catalog profile. Check
/// the same slot and metadata without adopting a new device-mode baseline.
pub(crate) fn hybrid_identity(
    link: &mut crate::link::Link,
    identity: &crate::model::Slot,
) -> Result<()> {
    ensure!(
        hybrid::test_connection(link.pid)
            && identity.identifies_bank()
            && onboard::polling_key(link, identity.id)? == *identity,
        "Advanced Shortcut Control scope changed"
    );
    Ok(())
}
/// Read-only verification for a scoped foreground input session.
pub fn active_via(
    pid: u16,
    routes: &crate::pairing::radio::Routes,
    slot: Option<u8>,
) -> Result<bool> {
    let mut link = crate::pairing::radio::controls(pid, routes)?;
    onboard::guard(&mut link, slot)?;
    let active = active_on(&mut link)?;
    onboard::guard(&mut link, slot)?;
    Ok(active)
}
pub fn desired(value: Value, game: bool) -> Option<bool> {
    match value {
        Value::Toggle(on) => Some(on),
        Value::GameOnly | Value::FullscreenOnly => Some(game),
        _ => None,
    }
}
pub fn local(prefs: &Preferences) -> Option<Value> {
    let flag = |label| {
        [TITLE, "Gaming mode"].into_iter().find_map(|name| {
            match prefs.get(&preference_key("Customize", name, label)) {
                Some(Preference::Toggle(on)) => Some(*on),
                _ => None,
            }
        })
    };
    Some(match (flag("Enabled")?, flag(ONLY)) {
        (true, Some(true)) if flag(FULLSCREEN) == Some(true) => Value::FullscreenOnly,
        (true, Some(true)) => Value::GameOnly,
        (on, _) => Value::Toggle(on),
    })
}
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    pub pid: u16,
    control: Control,
    slot: Option<u8>,
    mode: Value,
    initial: bool,
    current: bool,
}
impl Rule {
    pub fn select(
        s: &mut Session,
        prior: Option<Self>,
        change: Change,
        game: bool,
    ) -> Result<Option<Self>> {
        let pid = change.pid;
        let c = change.control;
        ensure!(
            matches!(c, Control::BladeGame | Control::GameMode { .. })
                && change.previous != change.next,
            "Invalid Gaming Mode change"
        );
        if prior.is_none() {
            ensure!(
                s.0.as_ref()
                    .is_some_and(|(_, allowed)| allowed.contains(&(c, change.previous))),
                "Read Gaming Mode first."
            );
        }
        let mut r = match (change.previous, prior) {
            (mode, Some(rule))
                if automatic(mode) && rule.mode == mode && rule.pid == pid && rule.control == c =>
            {
                rule
            }
            (Value::Toggle(initial), None) => Self {
                pid,
                control: c,
                slot: s.2,
                mode: change.next,
                initial,
                current: initial,
            },
            _ => bail!("Gaming Mode changed. Read controls again."),
        };
        let target = desired(change.next, game).context("Choose a Gaming Mode")?;
        r.set(s, target)?;
        r.mode = change.next;
        Ok(automatic(change.next).then_some(r))
    }
    fn set(&mut self, s: &mut Session, on: bool) -> Result<()> {
        let (link, allowed) = s.0.as_mut().context("Read Gaming Mode again")?;
        ensure!(
            link.pid == self.pid && s.2 == self.slot,
            "The keyboard or active profile changed."
        );
        onboard::guard(link, self.slot)?;
        let old = Value::Toggle(self.current);
        // Inspecting onboard memory replaces the connection and clears
        // allowed readings. An existing rule may resume on a fresh matching
        // read, but that read never grants permission to an unrelated edit.
        let saved = allowed
            .iter()
            .position(|(c, v)| *c == self.control && *v == old);
        ensure!(
            saved.is_some() || allowed.is_empty(),
            "Read Gaming Mode again"
        );
        if self.current == on || saved.is_none() {
            ensure!(
                self.control.read(link)? == old,
                "Gaming Mode changed outside UnSynapsed."
            );
        }
        if self.current != on {
            let next = Value::Toggle(on);
            self.control.change(link, old, next)?;
            self.current = on;
            if let Some(i) = saved {
                allowed[i].1 = next;
            }
        }
        Ok(())
    }
    /// Verify the old rule after a rejected selection without writing.
    pub fn verify_current(&self, s: &mut Session) -> Result<()> {
        let mut copy = *self;
        copy.set(s, self.current)
    }

    pub fn fullscreen(&self) -> bool {
        self.mode == Value::FullscreenOnly
    }
    pub fn needs_transition(&self, active: bool) -> bool {
        self.current != active
    }
    pub fn transition(&mut self, s: &mut Session, game: bool) -> Result<()> {
        self.set(s, game)
    }
    pub fn overlay(self, s: &Session, rows: &mut Readings) -> bool {
        if self.slot == s.2
            && let Some((_, Ok(v))) = rows.iter_mut().find(|(c, _)| *c == self.control)
            && *v == Value::Toggle(self.current)
        {
            *v = self.mode;
            return true;
        }
        false
    }
    pub fn follows(&self, id: u8) -> bool {
        self.slot == Some(id)
    }
    pub fn finish(mut self, s: &mut Session) -> Result<()> {
        if self.current != self.initial {
            self.set(s, self.initial)?;
        }
        Ok(())
    }
}
/// Scoped Hybrid LED transport. Keeps the original USB handle;
/// never reopens by PID after a failed read or a replacement arrival.
#[cfg(windows)]
pub struct HybridLed {
    scope: hybrid::session::Scope,
    link: crate::link::Link,
    slot: Option<u8>,
    control: Control,
    identity: crate::model::Slot,
    profile_check: std::time::Instant,
}

#[cfg(windows)]
impl HybridLed {
    pub fn open(scope: hybrid::session::Scope, identity: crate::model::Slot) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT
                && hybrid::test_connection(scope.unit.pid)
                && !scope.unit.bluetooth
                && scope.unit != scope.unit.persistent()
                && scope.slot == Some(identity.id)
                && !scope.profile.is_empty(),
            "Unvalidated Advanced Shortcut Control LED interface"
        );
        let product = super::PRODUCTS
            .get(&scope.unit.pid)
            .context("Unknown keyboard")?;
        let control = Control::GameMode { live: true };
        // Do not substitute the persistent Gaming Mode selector.
        ensure!(
            product.controls.contains(&control),
            "No registered live Gaming Mode LED"
        );
        ensure!(
            super::units::unique_usb(scope.unit.pid)? == scope.unit,
            "Advanced Shortcut Control USB arrival disconnected"
        );
        let mut link = super::units::Scope::Device(scope.unit).run(|| product.open_controls())?;
        // The original editor/worker slot is the authorization. Do not
        // adopt whichever bank happened to become active during startup.
        hybrid_identity(&mut link, &identity)?;
        // The coordinator immediately samples this exact transport, with
        // the scope rechecked on both sides. Do not duplicate that read.
        Ok(Self {
            slot: scope.slot,
            scope,
            link,
            control,
            identity,
            profile_check: std::time::Instant::now(),
        })
    }

    pub fn check(&self, scope: &hybrid::session::Scope) -> Result<()> {
        ensure!(
            scope == &self.scope,
            "Advanced Shortcut Control LED scope changed"
        );
        ensure!(
            super::units::unique_usb(scope.unit.pid)? == scope.unit,
            "Advanced Shortcut Control USB arrival disconnected"
        );
        Ok(())
    }

    pub fn read(&mut self) -> Result<bool> {
        self.check(&self.scope)?;
        if self.profile_check.elapsed() >= std::time::Duration::from_secs(1) {
            hybrid_identity(&mut self.link, &self.identity)?;
            self.profile_check = std::time::Instant::now();
        }
        onboard::guard(&mut self.link, self.slot)?;
        let Value::Toggle(on) = self.control.read(&mut self.link)? else {
            bail!("Unexpected Advanced Shortcut Control LED state");
        };
        onboard::guard(&mut self.link, self.slot)?;
        self.check(&self.scope)?;
        Ok(on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inspecting_memory_rechecks_only_the_existing_rule() -> Result<()> {
        let pid = 515;
        let c = control(&crate::catalog::PRODUCTS[&pid]).unwrap();
        let mut s = Session::from_controls(crate::catalog::tests::fake(pid), vec![], None);
        let old = Value::Toggle(false);
        let change = Change {
            pid,
            control: c,
            previous: old,
            next: Value::GameOnly,
        };
        assert!(Rule::select(&mut s, None, change, false).is_err());
        s.0.as_mut().unwrap().1.push((c, old));
        let mut r = Rule::select(&mut s, None, change, true)?.unwrap();
        s.0.as_mut().unwrap().1.clear();
        r.transition(&mut s, false)?;
        assert!(s.0.as_ref().unwrap().1.is_empty());
        r.transition(&mut s, true)?;
        r.finish(&mut s)?;
        assert_eq!(c.read(&mut s.0.as_mut().unwrap().0)?, old);
        let mut r = Rule {
            current: false,
            ..r
        };
        c.change(&mut s.0.as_mut().unwrap().0, old, Value::Toggle(true))?;
        assert!(r.transition(&mut s, false).is_err());
        assert_eq!(c.read(&mut s.0.as_mut().unwrap().0)?, Value::Toggle(true));
        Ok(())
    }
    #[test]
    fn only_a_running_game_enables_an_in_game_rule() {
        assert_eq!(desired(Value::GameOnly, false), Some(false));
        assert_eq!(desired(Value::GameOnly, true), Some(true));
        assert_eq!(desired(Value::FullscreenOnly, false), Some(false));
        assert_eq!(desired(Value::FullscreenOnly, true), Some(true));
        for game in [false, true] {
            for on in [false, true] {
                assert_eq!(desired(Value::Toggle(on), game), Some(on));
            }
        }
    }
    #[test]
    fn led_does_not_prove_ownership_after_a_physical_toggle_or_slot_change() {
        let control = Control::GameMode { live: true };
        let mut session = Session::default();
        let r = Rule {
            pid: 721,
            control,
            slot: None,
            mode: Value::GameOnly,
            initial: false,
            current: true,
        };
        let mut rows = vec![(control, Ok(Value::Toggle(true)))];
        assert!(r.overlay(&session, &mut rows));
        assert_eq!(rows[0].1, Ok(Value::GameOnly));
        rows[0].1 = Ok(Value::Toggle(false));
        assert!(!r.overlay(&session, &mut rows));
        assert_eq!(rows[0].1, Ok(Value::Toggle(false)));
        session.2 = Some(3);
        rows[0].1 = Ok(Value::Toggle(true));
        assert!(!r.overlay(&session, &mut rows));
    }
}
