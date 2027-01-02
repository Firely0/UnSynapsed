//! Fullscreen starts an override; the original process owns its lifetime.
//! Audio, Smart Polling and automatic keyboard Gaming Mode share this registry.
use std::path::{Path, PathBuf};

struct Entry<T> {
    pid: u32,
    name: String,
    executable: PathBuf,
    process: T,
}

struct Observation<T> {
    full: bool,
    name: String,
    entry: Option<Entry<T>>,
}

struct Sessions<T> {
    entries: Vec<Entry<T>>,
    observed: bool,
    // An untrackable fullscreen observation is not a confirmed exit. Keep
    // its uncertainty across missing foreground samples, for each filter.
    unresolved: Option<String>,
}

impl<T> Default for Sessions<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            observed: false,
            unresolved: None,
        }
    }
}

fn apply_revision<T>(state: &mut (u64, Sessions<T>), revision: u64) {
    if state.0 != revision {
        // Revoke old owners even after two rapid toggles.
        *state = (revision, Sessions::default());
    }
}

fn matches_app(apps: &str, name: &str) -> bool {
    apps.trim().is_empty()
        || apps
            .split(',')
            .any(|app| !name.is_empty() && app.trim().eq_ignore_ascii_case(name))
}

impl<T> Sessions<T> {
    fn update(
        &mut self,
        observation: Option<Observation<T>>,
        apps: &str,
        allowed: impl Fn(&str, &Path) -> bool,
        live: impl Fn(&T) -> Option<bool>,
    ) -> Option<(bool, String)> {
        // Always recheck saved exceptions, even if the owner is in the
        // background. An unknown process status is not a confirmed exit.
        self.entries.retain(|entry| {
            allowed(&entry.name, &entry.executable) && live(&entry.process) != Some(false)
        });
        if let Some(sample) = observation.as_ref() {
            // A protected or already exited foreground process cannot
            // create a lifetime session. Only a new observation can resolve
            // that uncertainty; a failed foreground read cannot.
            self.unresolved = (sample.full
                && !sample.entry.as_ref().is_some_and(|entry| {
                    allowed(&entry.name, &entry.executable) && live(&entry.process) == Some(true)
                }))
            .then(|| sample.name.clone());
        }
        let mut unknown = self
            .unresolved
            .as_ref()
            .is_some_and(|name| name.is_empty() || matches_app(apps, name));
        // Once a session has been observed, its confirmed lifetime is
        // authoritative even if the foreground query later becomes unknown.
        self.observed |= observation.is_some();
        if let Some(Observation {
            full: true,
            entry: Some(entry),
            ..
        }) = observation
            && allowed(&entry.name, &entry.executable)
            && live(&entry.process) == Some(true)
            && !self.entries.iter().any(|old| old.pid == entry.pid)
        {
            // Bound retained process handles without evicting live owners.
            if self.entries.len() < 256 {
                self.entries.push(entry);
            } else {
                unknown |= matches_app(apps, &entry.name);
                self.unresolved = Some(entry.name);
            }
        }
        // A second fullscreen app must not hide an earlier qualifying app
        // from a dedicated mouse's exact-name filter.
        for entry in self.entries.iter().rev() {
            if matches_app(apps, &entry.name) {
                match live(&entry.process) {
                    Some(true) => return Some((true, entry.name.clone())),
                    Some(false) => {}
                    None => unknown = true,
                }
            }
        }
        (self.observed && !unknown).then(|| (false, String::new()))
    }
}

#[cfg(windows)]
pub(super) struct Process {
    pub(super) pid: u32,
    pub(super) handle: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
impl Process {
    fn live(&self) -> Option<bool> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::WaitForSingleObject,
        };
        // The owned, non-inheritable synchronization handle identifies the
        // original process even if a later process reuses the numeric PID.
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Some(true),
            WAIT_OBJECT_0 => Some(false),
            _ => None,
        }
    }
}

#[cfg(windows)]
pub(super) fn active(apps: &str) -> Option<(bool, String)> {
    use std::sync::{LazyLock, Mutex};
    static SESSIONS: LazyLock<Mutex<(u64, Sessions<Process>)>> = LazyLock::new(Default::default);
    // Serialize the observation and publication across the audio and hardware
    // workers. A late observation cannot reinsert a stale foreground owner.
    let mut state = SESSIONS.lock().unwrap_or_else(|err| err.into_inner());
    let (return_on_focus_loss, revision) = super::gaming::focus_policy();
    apply_revision(&mut state, revision);
    if return_on_focus_loss {
        let sample = super::polling_observation(super::gaming::has_folders())?;
        let full = super::gaming::decision(Some(&sample))? && matches_app(apps, &sample.name);
        return (super::gaming::focus_policy().1 == revision).then_some((full, sample.name));
    }
    let observation = super::windows_observation(true, true, true).map(|sample| {
        let full = super::gaming::decision(Some(&sample)) == Some(true);
        let entry = sample
            .process
            .zip(sample.executable)
            .map(|(process, executable)| Entry {
                pid: process.pid,
                name: sample.name.clone(),
                executable,
                process,
            });
        Observation {
            full,
            name: sample.name,
            entry,
        }
    });
    if super::gaming::focus_policy().1 != revision {
        return None;
    }
    let result = state.1.update(
        observation,
        apps,
        super::gaming::session_allowed,
        Process::live,
    );
    if super::gaming::focus_policy().1 == revision {
        result
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    type Life = Rc<Cell<Option<bool>>>;

    fn fullscreen(pid: u32, name: &str, process: &Life) -> Observation<Life> {
        Observation {
            full: true,
            name: name.into(),
            entry: Some(Entry {
                pid,
                name: name.into(),
                executable: PathBuf::from(format!("C:/games/{name}")),
                process: process.clone(),
            }),
        }
    }

    fn desktop() -> Observation<Life> {
        Observation {
            full: false,
            name: "desktop".into(),
            entry: None,
        }
    }

    fn live(process: &Life) -> Option<bool> {
        process.get()
    }

    #[test]
    fn alt_tab_does_not_restore_until_the_original_process_exits() {
        let mut sessions = Sessions::default();
        let process = Rc::new(Cell::new(Some(true)));
        let allowed = |_: &str, _: &Path| true;
        assert_eq!(
            sessions.update(Some(fullscreen(1, "game.exe", &process)), "", allowed, live),
            Some((true, "game.exe".into()))
        );
        for _ in 0..5 {
            assert_eq!(
                sessions.update(Some(desktop()), "", allowed, live),
                Some((true, "game.exe".into()))
            );
        }
        process.set(Some(false));
        // Exit is observable independently of the foreground window.
        assert_eq!(
            sessions.update(None, "", allowed, live),
            Some((false, String::new()))
        );
        assert_eq!(
            sessions.update(None, "", allowed, live),
            Some((false, String::new()))
        );
    }

    #[test]
    fn exceptions_and_exact_filters_apply_to_background_owners() {
        let mut sessions = Sessions::default();
        let first = Rc::new(Cell::new(Some(true)));
        let second = Rc::new(Cell::new(Some(true)));
        let allowed = |_: &str, _: &Path| true;
        sessions.update(Some(fullscreen(1, "first.exe", &first)), "", allowed, live);
        sessions.update(
            Some(fullscreen(2, "second.exe", &second)),
            "",
            allowed,
            live,
        );
        assert_eq!(
            sessions.update(Some(desktop()), "FIRST.EXE", allowed, live),
            Some((true, "first.exe".into()))
        );
        let excluded = |name: &str, _: &Path| name != "first.exe";
        assert_eq!(
            sessions.update(Some(desktop()), "first.exe", excluded, live),
            Some((false, String::new()))
        );
        assert_eq!(
            sessions.update(Some(desktop()), "", excluded, live),
            Some((true, "second.exe".into()))
        );
        // Removing an exception does not rearm its background process.
        assert_eq!(
            sessions.update(Some(desktop()), "first.exe", allowed, live),
            Some((false, String::new()))
        );
        second.set(Some(false));
        assert_eq!(
            sessions.update(Some(desktop()), "", allowed, live),
            Some((false, String::new()))
        );
    }

    #[test]
    fn changing_focus_policy_revokes_previous_owners() {
        let mut state = (0, Sessions::default());
        let process = Rc::new(Cell::new(Some(true)));
        let allowed = |_: &str, _: &Path| true;
        assert_eq!(
            state
                .1
                .update(Some(fullscreen(1, "game.exe", &process)), "", allowed, live),
            Some((true, "game.exe".into()))
        );
        apply_revision(&mut state, 2);
        assert_eq!(
            state.1.update(Some(desktop()), "", allowed, live),
            Some((false, String::new()))
        );
        assert_eq!(
            state
                .1
                .update(Some(fullscreen(1, "game.exe", &process)), "", allowed, live),
            Some((true, "game.exe".into()))
        );
    }

    #[test]
    fn a_folder_exception_releases_the_background_owner() {
        let mut sessions = Sessions::default();
        let process = Rc::new(Cell::new(Some(true)));
        let allowed = |_: &str, _: &Path| true;
        sessions.update(Some(fullscreen(1, "game.exe", &process)), "", allowed, live);
        let allowed = |_: &str, path: &Path| !path.starts_with("C:/games");
        assert_eq!(
            sessions.update(Some(desktop()), "", allowed, live),
            Some((false, String::new()))
        );
    }

    #[test]
    fn untrackable_fullscreen_does_not_create_a_session() {
        let mut sessions: Sessions<Life> = Sessions::default();
        let allowed = |_: &str, _: &Path| true;
        let observation = Observation {
            full: true,
            name: "protected.exe".into(),
            entry: None,
        };
        assert_eq!(sessions.update(Some(observation), "", allowed, live), None);
        assert_eq!(
            sessions.update(Some(desktop()), "", allowed, live),
            Some((false, String::new()))
        );
    }

    #[test]
    fn untrackable_fullscreen_remains_unknown_when_foreground_sample_is_missing() {
        let mut sessions = Sessions::default();
        let first = Rc::new(Cell::new(Some(true)));
        let allowed = |_: &str, _: &Path| true;
        sessions.update(Some(fullscreen(1, "first.exe", &first)), "", allowed, live);
        let unknown = Observation {
            full: true,
            name: "protected.exe".into(),
            entry: None,
        };
        assert_eq!(
            sessions.update(Some(unknown), "", allowed, live),
            Some((true, "first.exe".into()))
        );
        first.set(Some(false));
        // Another fullscreen program was detected but could not be tracked.
        // Missing samples must not force audio/polling back to desktop.
        assert_eq!(sessions.update(None, "", allowed, live), None);
        assert_eq!(sessions.update(None, "protected.exe", allowed, live), None);
        assert_eq!(
            sessions.update(None, "first.exe", allowed, live),
            Some((false, String::new()))
        );
        assert_eq!(
            sessions.update(Some(desktop()), "", allowed, live),
            Some((false, String::new()))
        );
    }

    #[test]
    fn unknown_status_and_reused_pid_do_not_grant_a_new_session() {
        let mut sessions = Sessions::default();
        let original = Rc::new(Cell::new(Some(true)));
        let replacement = Rc::new(Cell::new(Some(true)));
        let allowed = |_: &str, _: &Path| true;
        sessions.update(
            Some(fullscreen(1, "game.exe", &original)),
            "",
            allowed,
            live,
        );
        original.set(None);
        assert_eq!(sessions.update(Some(desktop()), "", allowed, live), None);
        original.set(Some(false));
        assert_eq!(
            sessions.update(Some(desktop()), "", allowed, live),
            Some((false, String::new()))
        );
        assert_eq!(
            sessions.update(
                Some(fullscreen(1, "game.exe", &replacement)),
                "",
                allowed,
                live
            ),
            Some((true, "game.exe".into()))
        );
    }
}
