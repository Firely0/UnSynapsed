//! Explicit, one-shot Key Light group. Every unit has its own review,
//! identity, current state and final readback. Failed units never cause
//! blind retries or a rollback over independent controller changes.
use super::*;

pub const MAX_LINKED: usize = 11;
pub struct KeyPlan {
    units: Vec<(Light, bool)>,
    change: Setting,
}
pub type KeyResults = Vec<(Light, Result<bool, String>)>;
type Reviewed = (Light, Result<KeyChange, String>);
pub struct KeyReview(Vec<Reviewed>);

impl KeyPlan {
    pub fn new(first: Light, others: &[Light], change: Setting) -> Result<Self> {
        ensure!(
            (1..MAX_LINKED).contains(&others.len()),
            "Select 2 to 11 different Key Lights."
        );
        ensure!(
            !matches!(change, Setting::Power(_) | Setting::ColorMode(_)),
            "Use brightness on this model"
        );
        let mut units: Vec<(Light, bool)> = Vec::with_capacity(1 + others.len());
        for light in std::iter::once(first).chain(others.iter().copied()) {
            ensure!(
                light.saved()
                    && light.pid == KEY_LIGHT
                    && units
                        .iter()
                        .all(|&(l, _)| !l.same(light) && l.ip != light.ip),
                "Select 2 to 11 different Key Lights."
            );
            units.push((light, !units.is_empty()));
        }
        Ok(Self { units, change })
    }

    pub(in crate::wifi) fn review_with<T: Read + Write>(
        self,
        connect: impl Fn(Light) -> Result<Session<T>> + Sync,
    ) -> KeyReview {
        KeyReview(each(&self.units, |light, &follower| {
            let mut s = connect(light)?;
            s.verify(light)?;
            let change = s.prepare_key(self.change, follower)?;
            ensure!(
                change.before.is_some(),
                "Read lighting again before making this change."
            );
            Ok(change)
        }))
    }
}

impl KeyReview {
    pub fn items(&self) -> &[Reviewed] {
        &self.0
    }
    pub fn ready(&self) -> usize {
        self.0
            .iter()
            .filter(|(_, r)| r.as_ref().is_ok_and(KeyChange::changed))
            .count()
    }

    pub(in crate::wifi) fn apply_with<T: Read + Write>(
        self,
        connect: impl Fn(Light) -> Result<Session<T>> + Sync,
    ) -> KeyResults {
        each(&self.0, |light, result| {
            let reviewed = result.as_ref().map_err(|e| anyhow::anyhow!(e.clone()))?;
            if !reviewed.changed() {
                return Ok(false);
            }
            let mut s = connect(light)?;
            s.verify(light)?;
            let current = s.prepare_key(reviewed.setting, false)?;
            ensure!(
                current == *reviewed,
                "Lighting changed on the lamp. Refresh before editing."
            );
            s.write_key(current)?;
            Ok(true)
        })
    }
}

// Independent timeouts should not delay the other selected lights.
// KeyPlan::new bounds the number of sockets and threads to eleven.
fn each<A: Sync, B: Send>(
    rows: &[(Light, A)],
    op: impl Fn(Light, &A) -> Result<B> + Sync,
) -> Vec<(Light, Result<B, String>)> {
    std::thread::scope(|scope| {
        let tasks = rows
            .iter()
            .map(|(light, arg)| {
                let task = std::thread::Builder::new().spawn_scoped(scope, || op(*light, arg));
                (*light, task)
            })
            .collect::<Vec<_>>();
        tasks
            .into_iter()
            .map(|(light, task)| {
                let result = match task {
                    Ok(task) => task
                        .join()
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("Wi-Fi worker stopped"))),
                    Err(e) => Err(e.into()),
                };
                (light, result.map_err(|e| format!("{e:#}")))
            })
            .collect()
    })
}
