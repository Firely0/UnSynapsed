//! Only an explicit local profile selection can request this review. Import,
//! reconnect and foreground links keep the ordinary live-only request.
use super::*;
use crate::catalog::{
    Value,
    buttons::{LiveReading, mouse_dpi, stored::mouse_identity},
    units::{self, Unit},
};

#[derive(PartialEq, Eq)]
struct Before {
    mouse: [u8; 16],
    inventory: onboard::Inventory,
    buttons: Vec<(LiveReading, Option<crate::device::MacroStamp>)>,
    dpi: Option<Value>,
}

impl Before {
    fn read(link: &mut Link, plan: &Plan) -> Result<Self> {
        ensure!(
            link.pid == plan.pid && link.io.paired_receiver().is_none() && plan.can_review_macros(),
            "Could not identify the mouse"
        );
        let mouse = mouse_identity(link)?;
        let inventory = onboard::inspect(link)?;
        let active = inventory.key(inventory.active)?;
        ensure!(
            plan.manual
                .as_ref()
                .is_some_and(|(_, id)| id.is_none_or(|id| id == active.id))
                && plan.expected_key.as_ref().is_none_or(|key| key == &active),
            "The active mouse profile changed"
        );
        if let Some(count) = plan.plate {
            ensure!(
                crate::wheel::plate(link)? == count,
                "The side plate changed"
            );
        }
        let ids = mouse_inventory(link, MOUSE)?;
        let mut buttons = Vec::new();
        for key in &plan.keys {
            ensure!(
                key.id != 1 && ids.contains(&key.id),
                "Mouse button {} is unavailable",
                key.id
            );
            let target = Target {
                pid: plan.pid,
                id: key.id,
                shift: key.shift,
            };
            let reading = target.read_layers(link)?;
            ensure!(
                Binding::from_report(&reading.action).is_some() && reading.action[0] != 22,
                "Cannot safely restore {}",
                key.label
            );
            if let Output::Macro { binding, .. } = &key.action {
                Binding {
                    value: 1,
                    ..binding.clone()
                }
                .encode()?;
            }
            let original = Change::original_macro(link, reading.action)?;
            buttons.push((reading, original));
        }
        let dpi = if plan.dpi.is_some() {
            Some(
                mouse_dpi(&PRODUCTS[&plan.pid])
                    .context("Missing mouse control")?
                    .read_at(link, 0)?,
            )
        } else {
            None
        };
        Ok(Self {
            mouse,
            inventory,
            buttons,
            dpi,
        })
    }

    fn check(&self, link: &mut Link, plan: &Plan) -> Result<()> {
        ensure!(
            *self == Self::read(link, plan)?,
            "Device, assignment or macro changed. Review it again."
        );
        Ok(())
    }
}

impl Plan {
    pub fn can_review_macros(&self) -> bool {
        self.manual.is_some()
            && self
                .keys
                .iter()
                .any(|k| matches!(k.action, Output::Macro { .. }))
            && onboard::spec(self.pid)
                .is_some_and(|s| s.protocol == "rz25" && s.tx == MOUSE && s.allows_macro_bindings())
            && PRODUCTS.get(&self.pid).and_then(mouse_dpi).is_some()
    }

    fn review_macros(&self, link: &mut Link) -> Result<onboard::MacroPlan> {
        let mut wanted = BTreeMap::new();
        for key in &self.keys {
            if let Output::Macro { sequence, .. } = &key.action {
                wanted
                    .entry(sequence.name.clone())
                    .or_insert_with(|| sequence.clone());
            }
        }
        let names = wanted.keys().cloned().collect();
        onboard::MacroPlan::review(link, names, &wanted.into_values().collect::<Vec<_>>())
    }
}

/// The original selection and the exact compiled actions travel with the
/// one-shot approval. Neither the ticket nor its permission is serialized.
pub struct Activation {
    plan: Plan,
    unit: Unit,
    previous: String,
    review: Option<(Before, onboard::MacroPlan)>,
    approved: bool,
}

impl Activation {
    pub fn new(plan: Plan, unit: Unit, previous: String) -> Self {
        Self {
            plan,
            unit,
            previous,
            review: None,
            approved: false,
        }
    }
    pub fn plan(&self) -> &Plan {
        &self.plan
    }
    pub fn unit(&self) -> Unit {
        self.unit
    }
    pub fn current(&self, unit: Option<Unit>, previous: &str) -> bool {
        unit == Some(self.unit) && previous == self.previous
    }
    pub fn missing(&self) -> impl Iterator<Item = &String> {
        self.review.iter().flat_map(|(_, macros)| macros.missing())
    }
    pub fn approve(&mut self) {
        self.approved = self.review.is_some();
    }
    pub fn apply(
        self,
        routes: &radio::Routes,
        profiles: &mut BTreeMap<u16, Applied>,
    ) -> Result<Option<Self>> {
        let link = radio::controls(self.plan.pid, routes).context(Step::Open)?;
        self.apply_on(link, profiles)
    }

    pub(crate) fn apply_on(
        mut self,
        mut link: Link,
        profiles: &mut BTreeMap<u16, Applied>,
    ) -> Result<Option<Self>> {
        let Some(review) = self.prepare(&mut link).context(Step::Macro)? else {
            return Ok(Some(self));
        };
        Request {
            plan: self.plan,
            focus: None,
        }
        .apply_reviewed(link, profiles, Some(&review))?;
        Ok(None)
    }

    /// The first pass either reuses verified copies or returns a read-only
    /// review. A stale confirmation cannot cause another prompt or upload.
    pub(in crate::catalog) fn prepare(
        &mut self,
        link: &mut Link,
    ) -> Result<Option<onboard::MacroPlan>> {
        ensure!(
            !self.unit.bluetooth
                && self.unit.pid == link.pid
                && self.plan.pid == link.pid
                && units::selected() == Some(self.unit)
                && link.io.paired_receiver().is_none()
                && self.plan.can_review_macros(),
            "Could not identify the mouse"
        );
        let macros = self.plan.review_macros(link)?;
        let Some((before, reviewed)) = self.review.take() else {
            if macros.missing().next().is_none() {
                return Ok(Some(macros));
            }
            self.review = Some((Before::read(link, &self.plan)?, macros));
            return Ok(None);
        };
        ensure!(
            std::mem::take(&mut self.approved) && reviewed == macros,
            "Device, assignment or macro changed. Review it again."
        );
        before.check(link, &self.plan)?;
        let ids = macros.resolve_checked(link, &before.inventory, |link| {
            before.check(link, &self.plan)
        })?;
        let verified = self.plan.review_macros(link)?;
        ensure!(
            verified.matches(&ids),
            "The upload did not match the approved macro."
        );
        before.check(link, &self.plan)?;
        Ok(Some(verified))
    }
}
