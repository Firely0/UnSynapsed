//! Nonblocking view of native Wayland focus. The desktop registers one
//! provider before starting workers. No display or session is opened in
//! command-line tools or by a test binary.
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Fullscreen,
    Input,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Window {
    /// Session-local token for one uninterrupted, verified focus interval.
    /// A process ID, app ID, title or fullscreen flag is insufficient.
    pub id: Option<u64>,
    pub program: Option<Arc<PathBuf>>,
    pub fullscreen: Option<bool>,
}

impl Window {
    pub(super) fn name(&self) -> Option<String> {
        let name = self.program.as_ref()?.file_name()?.to_str()?;
        (!name.is_empty()).then(|| name.to_owned())
    }
}

type Provider = fn(Use) -> Option<Window>;
static PROVIDER: OnceLock<Provider> = OnceLock::new();

pub fn install(provider: Provider) {
    let _ = PROVIDER.set(provider);
}

pub(super) fn current(purpose: Use) -> Option<Window> {
    PROVIDER.get()?(purpose)
}

pub(super) fn input() -> Option<Window> {
    let w = current(Use::Input)?;
    w.program.as_ref()?;
    w.id.filter(|&id| id != 0)?;
    Some(w)
}
