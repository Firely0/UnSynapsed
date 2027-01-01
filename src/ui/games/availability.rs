//! An absent store listing is not proof of an uninstall. Check only the
//! exact saved program path on a bounded background worker. This status is
//! purely visual; it never arms, retargets or clears an existing rule.
use super::*;
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

const INTERVAL: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Availability {
    #[default]
    Unknown,
    Present,
    Missing,
}

impl Availability {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Present => "Installed",
            Self::Missing => "Unavailable",
        }
    }
}

fn probe(path: &Path) -> Availability {
    if !crate::storage::local(path) {
        return Availability::Unknown;
    }
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => Availability::Present,
        Ok(_) => Availability::Missing,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Availability::Missing
        }
        Err(_) => Availability::Unknown,
    }
}

type Snapshot = BTreeMap<PathBuf, Availability>;

#[derive(Default)]
pub(super) struct State {
    pending: Option<Receiver<Snapshot>>,
    requested: BTreeSet<PathBuf>,
    checked: Snapshot,
    last: Option<Instant>,
    dirty: bool,
}

impl State {
    pub(super) fn status(&self, rule: &Game) -> Availability {
        rule.program
            .as_ref()
            .and_then(|path| self.checked.get(path))
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn refresh(&mut self) {
        self.dirty = true;
    }

    pub(super) fn poll(&mut self, ctx: &Context, games: &crate::games::Games, visible: bool) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.checked = snapshot;
                    self.pending = None;
                }
                Err(TryRecvError::Disconnected) => {
                    // A failed worker cannot prove a game was removed.
                    self.checked.clear();
                    self.pending = None;
                }
                Err(TryRecvError::Empty) => (),
            }
        }
        if !visible || unsynapsed_engine::TEST_SUPPORT {
            return;
        }
        let paths: BTreeSet<_> = games
            .values()
            .filter(|rule| !rule.removed)
            .filter_map(|rule| rule.program.clone())
            .collect();
        if self.pending.is_none()
            && (self.dirty
                || paths != self.requested
                || self.last.is_none_or(|last| last.elapsed() >= INTERVAL))
        {
            self.checked.retain(|path, _| paths.contains(path));
            self.requested = paths.clone();
            self.dirty = false;
            self.last = Some(Instant::now());
            if !paths.is_empty() {
                let (tx, rx) = mpsc::sync_channel(1);
                let wake = ctx.clone();
                if std::thread::Builder::new()
                    .name("game-availability".into())
                    .spawn(move || {
                        let found = paths
                            .into_iter()
                            .map(|p| {
                                let status = probe(&p);
                                (p, status)
                            })
                            .collect();
                        let _ = tx.send(found);
                        wake.request_repaint();
                    })
                    .is_ok()
                {
                    self.pending = Some(rx);
                } else {
                    self.checked.clear();
                }
            }
        }
        ctx.request_repaint_after(INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_program_availability_recovers_without_changing_saved_rule() {
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("chosen.exe");
        let rule = Game {
            program: Some(executable.clone()),
            ..Game::new_link()
        };
        let mut state = State::default();
        for present in [true, false, true] {
            if present {
                std::fs::write(&executable, b"fixture").unwrap();
            } else {
                std::fs::remove_file(&executable).unwrap();
            }
            let status = probe(&executable);
            assert_eq!(
                status,
                if present {
                    Availability::Present
                } else {
                    Availability::Missing
                }
            );
            let (tx, rx) = mpsc::sync_channel(1);
            tx.send(BTreeMap::from([(executable.clone(), status)]))
                .unwrap();
            state.pending = Some(rx);
            let saved = BTreeMap::from([("chosen.exe".into(), rule.clone())]);
            state.poll(&Context::default(), &saved, false);
            assert_eq!(state.status(&rule), status);
            assert_eq!(saved["chosen.exe"], rule);
        }
        assert_eq!(state.status(&Game::new_link()), Availability::Unknown);
        let another = Game {
            program: Some(dir.path().join("other.exe")),
            ..rule
        };
        assert_eq!(state.status(&another), Availability::Unknown);
    }
}
