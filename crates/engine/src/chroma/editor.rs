//! The optional native client can offer one Chroma v1 animation to a user
//! already waiting in Settings. Only timing and RGB data cross the boundary.
//! No file or event names, window commands, hardware access or write-back.
use super::{
    Feed, State,
    animation::{self, Animation},
};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const BLOCK: usize = 256 * 1024;
const WAIT: Duration = Duration::from_secs(60);

/// A title is a label, never an identity. Bind to one live registration.
pub struct Source {
    pub title: String,
    id: u64,
    generation: u64,
}

pub enum Delivery {
    Waiting,
    Received { clip: Arc<Animation>, play: bool },
    Closed,
}

enum Phase {
    Waiting,
    Receiving {
        bytes: Vec<u8>,
        size: usize,
        play: bool,
    },
    Decoding,
    Ready(Arc<Animation>, bool),
    Editing,
    Closed,
}

pub(super) struct Transfer {
    pub(super) owner: u64,
    generation: u64,
    token: u32,
    deadline: Instant,
    phase: Mutex<Phase>,
}

/// The desktop holds the only lasting strong reference. Dropping it cancels
/// a transfer or tells the originating app that the editor has closed.
pub struct Dialog {
    feed: Feed,
    grant: Arc<Transfer>,
}

impl State {
    /// A worker may still hold a short-lived reference while decoding the
    /// last block. Invalidate that block too. A fully acknowledged draft
    /// belongs to the user even if its sender disconnects immediately.
    pub(super) fn disconnect_editor(&mut self) {
        if let Some(grant) = std::mem::take(&mut self.editor).upgrade() {
            grant.cancel_pending();
        }
    }

    pub(super) fn revoke_editor(&mut self, title: &str) {
        if self.editor.upgrade().is_some_and(|grant| {
            self.clients
                .get(&grant.owner)
                .is_none_or(|client| client.title == title)
        }) {
            self.disconnect_editor();
        }
    }

    fn editor_mask(&self, owner: u64) -> Option<u8> {
        let client = self.clients.get(&owner)?;
        let policy = self.rules.get(&client.title).copied().unwrap_or_default();
        let mask = client.registered & !policy.excluded;
        (self.listening
            && client.editor_source
            && !policy.paused
            && mask != 0
            && !self
                .clients
                .iter()
                .any(|(&id, c)| id != owner && c.title == client.title))
        .then_some(mask)
    }
}

impl Feed {
    pub fn editor_sources(&self) -> Vec<Source> {
        let state = self.state();
        state
            .clients
            .iter()
            .filter_map(|(&id, c)| {
                state.editor_mask(id)?;
                Some(Source {
                    title: c.title.clone(),
                    id,
                    generation: state.generation,
                })
            })
            .collect()
    }

    pub fn receive_animation(&self, source: &Source) -> Option<Dialog> {
        let mut bytes = [0; 4];
        SystemRandom::new().fill(&mut bytes).ok()?;
        let mut state = self.state();
        state.editor_mask(source.id)?;
        if state.generation != source.generation
            || state.editor.upgrade().is_some()
            || state.clients.get(&source.id)?.title != source.title
        {
            return None;
        }
        let grant = Arc::new(Transfer {
            owner: source.id,
            generation: source.generation,
            token: u32::from_le_bytes(bytes).max(1),
            deadline: Instant::now() + WAIT,
            phase: Mutex::new(Phase::Waiting),
        });
        state.editor = Arc::downgrade(&grant);
        Some(Dialog {
            feed: self.clone(),
            grant,
        })
    }

    fn editor_grant(&self, id: u64) -> Option<(Arc<Transfer>, u8)> {
        let state = self.state();
        let grant = state.editor.upgrade()?;
        if grant.owner != id || grant.generation != state.generation {
            return None;
        }
        Some((grant, state.editor_mask(id)?))
    }

    pub(super) fn editor_request(&self, id: u64, method: &str, body: &Value) -> Option<Value> {
        // No hardware or global feed lock during a large decode.
        let active = self.editor_grant(id);
        if method == "GET" {
            let (open, token) = active
                .as_ref()
                .and_then(|(grant, _)| grant.status())
                .unwrap_or_default();
            return Some(json!({"result":0, "open":open, "ready":token != 0, "token":token}));
        }
        let (grant, allowed) = active?;
        let (received, open) = grant.append(body, allowed)?;
        Some(json!({"result":0, "received":received, "open":open}))
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        self.grant.cancel_pending();
    }
}

impl Dialog {
    /// Atomically stop accepting blocks and keep any clip whose final
    /// acknowledgment won the race with closing or hiding the editor.
    pub fn close(self) -> Option<Arc<Animation>> {
        let mut phase = self.grant.phase.lock().ok()?;
        if let Phase::Ready(clip, _) = std::mem::replace(&mut *phase, Phase::Closed) {
            Some(clip)
        } else {
            None
        }
    }

    /// Claim the animation once, only if the user is still waiting for the
    /// same session. Keep this Dialog with the local draft until dismissed.
    pub fn poll(&self) -> Delivery {
        let Some((current, allowed)) = self.feed.editor_grant(self.grant.owner) else {
            return Delivery::Closed;
        };
        if !Arc::ptr_eq(&current, &self.grant) {
            return Delivery::Closed;
        }
        let Ok(mut phase) = self.grant.phase.lock() else {
            return Delivery::Closed;
        };
        match &*phase {
            Phase::Ready(clip, play) if allowed & clip.kind().bit() != 0 => {
                let result = Delivery::Received {
                    clip: clip.clone(),
                    play: *play,
                };
                *phase = Phase::Editing;
                result
            }
            Phase::Waiting | Phase::Receiving { .. } | Phase::Decoding
                if Instant::now() < self.grant.deadline =>
            {
                Delivery::Waiting
            }
            _ => Delivery::Closed,
        }
    }
}

impl Transfer {
    fn cancel_pending(&self) {
        if let Ok(mut phase) = self.phase.lock()
            && matches!(
                *phase,
                Phase::Waiting | Phase::Receiving { .. } | Phase::Decoding
            )
        {
            *phase = Phase::Closed;
        }
    }

    fn status(&self) -> Option<(bool, u32)> {
        match &*self.phase.lock().ok()? {
            Phase::Waiting if Instant::now() < self.deadline => Some((false, self.token)),
            Phase::Ready(..) | Phase::Editing => Some((true, 0)),
            _ => None,
        }
    }

    fn append(&self, body: &Value, allowed: u8) -> Option<(usize, bool)> {
        if body["token"].as_u64()? != u64::from(self.token)
            || Instant::now() >= self.deadline
            || body.as_object()?.len() != 5
        {
            return None;
        }
        let size = usize::try_from(body["size"].as_u64()?).ok()?;
        let offset = usize::try_from(body["offset"].as_u64()?).ok()?;
        let play = body["play"].as_bool()?;
        let data = body["data"].as_str()?.as_bytes();
        if !(10..=animation::MAX_BYTES).contains(&size)
            || offset >= size
            || data.len() != (size - offset).min(BLOCK) * 2
        {
            return None;
        }
        let bytes = decode(data)?;
        let mut phase = self.phase.lock().ok()?;
        let mut all = match &mut *phase {
            Phase::Waiting if offset == 0 => Vec::new(),
            Phase::Receiving {
                bytes,
                size: expected,
                play: auto,
            } if offset == bytes.len() && size == *expected && play == *auto => {
                std::mem::take(bytes)
            }
            _ => return None,
        };
        all.extend_from_slice(&bytes);
        let received = all.len();
        if received < size {
            *phase = Phase::Receiving {
                bytes: all,
                size,
                play,
            };
            return Some((received, false));
        }
        *phase = Phase::Decoding;
        drop(phase);
        let parsed = animation::parse(&all).ok();
        let mut phase = self.phase.lock().ok()?;
        if matches!(*phase, Phase::Decoding)
            && let Some(clip) = parsed
            && clip.kind().bit() & allowed != 0
            && Instant::now() < self.deadline
        {
            *phase = Phase::Ready(Arc::new(clip), play);
            Some((received, true))
        } else {
            *phase = Phase::Closed;
            None
        }
    }
}

fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let nibble = |b: u8| char::from(b).to_digit(16).map(|v| v as u8);
    text.as_chunks::<2>()
        .0
        .iter()
        .map(|&[a, b]| Some(nibble(a)? << 4 | nibble(b)?))
        .collect()
}

#[cfg(test)]
pub(super) mod tests;
