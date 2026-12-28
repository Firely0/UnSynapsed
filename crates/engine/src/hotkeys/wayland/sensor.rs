//! A reviewed, physical stand event needs no GlobalShortcuts grant or
//! synthetic trigger. This grant belongs to the active rule and watcher.
//! It cannot be borrowed by keyboard links and does not survive a lock.
use super::*;

const REQUIRED: &str = "Enable input for the headset stand in Automations.";
pub struct Sensor {
    state: Arc<State>,
    since: Arc<OnceLock<Instant>>,
    kinds: BTreeSet<Kind>,
    _cancel: tokio::sync::oneshot::Sender<()>,
}
impl Drop for Sensor {
    fn drop(&mut self) {
        self.state.closed.store(true, Ordering::SeqCst);
    }
}
impl Sensor {
    pub fn start(kinds: BTreeSet<Kind>, native: bool, wake: Wake) -> Self {
        let state = Arc::new(State::default());
        let (send, stop) = tokio::sync::oneshot::channel();
        let since = Arc::new(OnceLock::new());
        let session = Self {
            state: state.clone(),
            since: since.clone(),
            kinds: kinds.clone(),
            _cancel: send,
        };
        spawn(state, stop, wake.clone(), move |state| async move {
            ensure!(
                !crate::TEST_SUPPORT && session_available() && supported(&kinds),
                REQUIRED
            );
            ensure!(
                crate::games::wayland::available(),
                "Wayland needs a compatible focus provider. On GNOME or KDE, enable UnSynapsed Focus."
            );
            device::unlocked(async {
                let needs = Needs::new(kinds.iter().copied());
                let mut portal = if native || needs.input == 0 {
                    None
                } else {
                    Some(Portal::open().await?)
                };
                let access = match &mut portal {
                    Some(p) => playback(p, &state, needs).await?,
                    None if needs.input == 0 => Access::commands(&state),
                    None => device::prepare_output(needs, &state).await?,
                };
                for &kind in &kinds {
                    if let Some(error) = access.unavailable(kind) {
                        bail!(error)
                    }
                }
                *state.status.lock().unwrap() = Some(Ok(Grant {
                    bound: BTreeSet::new(),
                    playback: Ok(Some(access.clone())),
                }));
                let _ = since.set(Instant::now());
                wake.now();
                let mut refresh = tokio::time::interval(Duration::from_secs(2));
                loop {
                    tokio::select! {
                        _=refresh.tick()=>{crate::foreground::shortcut_window();}
                        result=remote_closed(&mut portal,&access)=>return result,
                    }
                }
            })
            .await
        });
        session
    }
    pub fn status(&self) -> Result<()> {
        self.access().map(drop)
    }
    pub fn approve(
        &self,
        kind: Kind,
        time: Instant,
        window: &crate::foreground::Target,
    ) -> Result<Access> {
        let mut approved = self.access()?.restrict(kind);
        ensure!(
            self.kinds.contains(&kind)
                && self.since.get().is_some_and(|&since| time >= since)
                && window.focused(),
            REQUIRED
        );
        approved.window = Some(window.window);
        ensure!(approved.sensor_event(), REQUIRED);
        Ok(approved)
    }
    fn access(&self) -> Result<Access> {
        let status = self.state.status.lock().unwrap();
        match &*status {
            Some(Ok(Grant {
                playback: Ok(Some(access)),
                ..
            })) if access.active() => {
                for kind in &self.kinds {
                    if let Some(error) = access.unavailable(*kind) {
                        bail!(error)
                    }
                }
                Ok(access.clone())
            }
            Some(Err(error)) => bail!("{error}"),
            None => bail!(PENDING),
            _ => bail!(REQUIRED),
        }
    }
}

fn session_available() -> bool {
    session() && crate::screencast::available()
}
fn supported(kinds: &BTreeSet<Kind>) -> bool {
    !kinds.is_empty()
        && kinds.iter().all(|k| {
            matches!(
                k,
                Kind::Macro
                    | Kind::Timeline { .. }
                    | Kind::KeyMacro { .. }
                    | Kind::MouseMacro { .. }
                    | Kind::Commands
                    | Kind::Text
                    | Kind::Media
            )
        })
}

async fn remote_closed(portal: &mut Option<Portal>, access: &Access) -> Result<()> {
    let Some(p) = portal else {
        return future::pending().await;
    };
    let wire = access.wire()?;
    loop {
        let msg = p.signal().await?;
        let hdr = msg.header();
        if hdr.interface().is_some_and(|i| i == SESSION)
            && hdr.path().is_some_and(|path| path == &*wire.remote)
            && hdr.member().is_some_and(|m| m == "Closed")
        {
            bail!("Desktop access ended. Enable the shortcut again to reconnect.")
        }
        if let Some(clipboard) = &access.clipboard {
            clipboard.signal(&msg, access)?;
        }
    }
}

impl Access {
    pub(crate) fn sensor_event(&self) -> bool {
        self.activation.is_none() && self.has_window()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stand_requests_are_narrow_and_never_start_a_test_session() {
        let rules = BTreeSet::from([Kind::Media, Kind::Text]);
        assert!(supported(&rules));
        assert_eq!(
            Needs::new(rules),
            Needs {
                input: routes::KEYBOARD,
                text: true,
                absolute: false
            }
        );
        assert!(!supported(&BTreeSet::new()));
        for kind in [
            Kind::Profile,
            Kind::Lighting,
            Kind::Launch,
            Kind::Mouse,
            Kind::Record,
        ] {
            assert!(!supported(&BTreeSet::from([Kind::Text, kind])));
        }
        let (send, _stop) = tokio::sync::oneshot::channel();
        let state = Arc::new(State::default());
        let s = Sensor {
            state: state.clone(),
            since: Default::default(),
            kinds: BTreeSet::from([Kind::Macro]),
            _cancel: send,
        };
        assert!(s.status().is_err());
        drop(s);
        assert!(!state.playable());
    }
}
