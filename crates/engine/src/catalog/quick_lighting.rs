//! Quick edits target the live decorative zones on this connection.
//! Saving a verified static color to a slot needs its own review and
//! confirmation. A separate confirmed keyboard frame never edits a zone.
use super::{
    Change, Control, Link, PRODUCTS, Session, Value, effect_control, onboard, presets, regions,
    scenes, system::static_frame, units,
};
use anyhow::{Context, Result, bail, ensure};

pub mod matrix;

enum Keyboard {
    Static(static_frame::Frame),
    Standard(matrix::Command),
}

// Synapse marks these mice isNonChromaDevice. They still implement
// 0F/02 on the fixed logo (and on the wheel on the original editions).
// Keep the catalog's explicit LED list and the edition's reported color.
// Neither the RGB zone discovery path nor the Studio frame protocol applies.
pub fn monochrome(pid: u16) -> bool {
    matches!(pid, 0x6e | 0x71 | 0x98)
}

pub(super) fn fixed_effect(pid: u16, c: Control) -> Option<Control> {
    if monochrome(pid)
        && let Control::Brightness {
            tx: 0x3f,
            extended: true,
            zone,
        } = c
        && (zone == 4 || (zone == 1 && pid != 0x98))
    {
        Some(Control::Effect {
            tx: 0x3f,
            zone,
            mask: 0b110,
        })
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Zone {
    pub tx: u8,
    pub id: u8,
    pub level: u8,
    pub effect: Option<(Control, Value)>,
}
impl Zone {
    pub fn control(self) -> Control {
        Control::Zone {
            tx: self.tx,
            zone: self.id,
        }
    }
    pub fn read(pid: u16, actual: &[(Control, Value)]) -> Result<Vec<Self>> {
        ensure!(
            scenes::candidate(pid),
            "No live lighting endpoint on this connection"
        );
        let mut zones = Vec::new();
        for &(c, v) in actual {
            let Control::Zone { tx, zone } = c else {
                continue;
            };
            let Value::Brightness(level) = v else {
                bail!("Invalid lighting region")
            };
            ensure!(
                PRODUCTS[&pid].controls.contains(&Control::Chroma(tx)),
                "Unknown lighting interface"
            );
            ensure!(
                !zones.iter().any(|z: &Self| z.id == zone),
                "Ambiguous lighting zone"
            );
            let mut effects = actual.iter().copied().filter(|(c, _)| {
                matches!(
                    c,
                    Control::Effect { tx: t, zone: z, .. } if *t == tx && *z == zone
                )
            });
            let effect = effects.next();
            ensure!(effects.next().is_none(), "Duplicate effect response");
            zones.push(Self {
                tx,
                id: zone,
                level,
                effect,
            });
        }
        ensure!(!zones.is_empty(), "Read the live brightness levels first");
        if PRODUCTS[&pid].model == 0xa7 {
            ensure!(
                [4, 5]
                    .into_iter()
                    .all(|id| zones.iter().any(|z| z.id == id)),
                "Read both logo and backlight levels first."
            );
        }
        Ok(zones)
    }
}
/// A request to inspect a slot. An onboard brightness capability only
/// permits the probe. The slot must confirm each effect independently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticColor {
    pub pid: u16,
    pub slot: crate::model::Slot,
    pub profile: String,
    pub color: [u8; 3],
}
impl StaticColor {
    pub fn capacity(pid: u16) -> Option<u8> {
        let spec = onboard::spec(pid)?;
        (matches!(spec.protocol, "rz25" | "oled")
            && spec.feature("brightness")
            && scenes::candidate(pid))
        .then_some(spec.slots)
    }
    pub fn accepts_live(color: [u8; 3], live: Value) -> bool {
        live == Value::Effect(1, color)
            || matches!(
                live,
                Value::Effect(3, _) | Value::Preset(presets::Preset::Spectrum(_))
            )
    }
}

struct Stored {
    request: StaticColor,
    unit: Option<units::Unit>,
    mode: onboard::LightingMode,
    live: Value,
    approved: bool,
}

pub struct Plan {
    edits: Vec<Change>,
    keyboard: Option<Keyboard>,
    stored: Option<Box<Stored>>,
    pub pid: u16,
    zones: Vec<Control>,
}
impl Plan {
    /// Only direct live-zone changes can be repeated after reconnect. A
    /// reviewed slot write and a streamed frame have different lifetimes.
    pub fn live_edits(&self) -> &[Change] {
        if self.stored.is_none() && self.keyboard.is_none() {
            &self.edits
        } else {
            &[]
        }
    }

    pub fn fixed(pid: u16, actual: &[(Control, Value)], name: &str) -> Result<Self> {
        let id = match name {
            "Static" => 1,
            "Breathing" => 2,
            _ => bail!("No supported quick effects"),
        };
        ensure!(monochrome(pid), "No supported quick effects");
        let mut edits = Vec::new();
        for control in PRODUCTS[&pid]
            .controls
            .iter()
            .filter_map(|&c| fixed_effect(pid, c))
        {
            let mut rows = actual.iter().filter(|(c, _)| *c == control);
            let Some(&(_, previous @ Value::Effect(1 | 2, color))) = rows.next() else {
                bail!("Unknown previous lighting effect")
            };
            ensure!(rows.next().is_none(), "Duplicate effect response");
            edits.push(Change {
                pid,
                control,
                previous,
                next: Value::Effect(id, color),
            });
        }
        ensure!(!edits.is_empty(), "No supported quick effects");
        Ok(Self {
            pid,
            edits,
            zones: vec![],
            stored: None,
            keyboard: None,
        })
    }

    pub fn build(
        pid: u16,
        actual: &[(Control, Value)],
        level: Option<u8>,
        effect: Option<Value>,
    ) -> Result<Self> {
        let keyboard = match effect {
            Some(Value::Effect(1, color)) if pid == static_frame::PID => Some(Keyboard::Static(
                static_frame::Frame::prepare(pid, actual, color)?,
            )),
            Some(v) if matrix::mask(pid, actual).is_some() => Some(Keyboard::Standard(
                matrix::Command::prepare(pid, actual, v)?,
            )),
            _ => None,
        };
        if keyboard.is_some() {
            ensure!(
                level.is_none(),
                "Apply keyboard color and brightness separately."
            );
            return Ok(Self {
                pid,
                edits: Vec::new(),
                zones: Vec::new(),
                stored: None,
                keyboard,
            });
        }
        let zones = Zone::read(pid, actual)?;
        let mut edits = Vec::new();
        if let Some(next) = effect {
            for zone in &zones {
                let (control, previous) = zone.effect.with_context(|| {
                    format!("Read the current effect for zone {} first", zone.id)
                })?;
                let Control::Effect { mask, .. } = control else {
                    bail!("Unknown lighting zone")
                };
                ensure!(
                    presets::supported_on(pid, mask, next, Some(previous)),
                    "{} does not support this preset. Choose an individual zone or another effect.",
                    control.label()
                );
                ensure!(
                    matches!(previous, Value::Effect(8, _)) || presets::supported(mask, previous),
                    "Unknown previous lighting effect"
                );
                edits.push(Change {
                    pid,
                    control,
                    previous,
                    next,
                });
            }
        }
        if let Some(raw) = level {
            for &zone in &zones {
                edits.push(Change {
                    pid,
                    control: zone.control(),
                    previous: Value::Brightness(zone.level),
                    next: Value::Brightness(raw),
                });
            }
        }
        ensure!(
            edits.iter().any(|c| c.previous != c.next),
            "All live zones already match"
        );
        Ok(Self {
            pid,
            edits,
            keyboard: None,
            stored: None,
            zones: zones.into_iter().map(Zone::control).collect(),
        })
    }
    pub fn storage(&self) -> Option<&StaticColor> {
        self.stored.as_ref().map(|s| &s.request)
    }
    /// Only a positive response to the slot confirmation may call this.
    pub fn approve_storage(&mut self) {
        if let Some(stored) = &mut self.stored {
            stored.approved = true;
        }
    }
    fn guard(&self, l: &mut Link, baseline: Option<u8>) -> Result<()> {
        if let Some(stored) = &self.stored {
            let slot = &stored.request.slot;
            ensure!(
                l.pid == stored.request.pid && stored.unit == units::selected(),
                "The lighting device changed. Review the color again."
            );
            ensure!(
                baseline
                    == (StaticColor::capacity(l.pid).is_some_and(|n| n > 1)).then_some(slot.id),
                "The active slot changed. Read controls again."
            );
            let (current, mode) = onboard::lighting_key(l, slot.id)?;
            ensure!(
                current == *slot && mode == stored.mode,
                "The active slot or device mode changed. Review the color again."
            );
        } else {
            onboard::guard(l, baseline)?;
        }
        Ok(())
    }
    fn read(&self, l: &mut Link, control: Control) -> Result<Value> {
        if let Some(request) = self.storage() {
            control.read_at(l, request.slot.id)
        } else {
            control.read(l)
        }
    }
    fn change(&self, l: &mut Link, control: Control, old: Value, new: Value) -> Result<()> {
        if let Some(request) = self.storage() {
            let slot = request.slot.id;
            control.write_at(l, slot, old, new)?;
            l.confirm(|l| Ok(control.read_at(l, slot)? == new), control.label())
        } else {
            control.change(l, old, new)
        }
    }
    pub fn keyboard_command(&self) -> bool {
        self.keyboard.is_some()
    }
    pub fn external(&self) -> bool {
        self.keyboard_command()
            || self
                .edits
                .iter()
                .any(|c| matches!(c.previous, Value::Effect(8, _)))
    }
    pub fn confirmation(&self) -> String {
        let device = format!("{} (1532:{:04X})", PRODUCTS[&self.pid].name, self.pid);
        let mut msg = if let Some(request) = self.storage() {
            format!(
                "Save the static color from “{}” to {device}, onboard slot {} ({})?\n",
                request.profile, request.slot.id, request.slot.label
            )
        } else {
            format!("Apply lighting to {device}?\n")
        };
        if let Some(action) = &self.keyboard {
            msg.push_str(&match action {
                Keyboard::Static(frame) => frame.confirmation(),
                Keyboard::Standard(command) => command.confirmation(),
            });
            return msg;
        }
        for c in self.edits.iter().filter(|c| c.previous != c.next) {
            msg.push_str(&format!(
                "\n{} · {} → {}",
                c.control.label(),
                c.previous.display(),
                c.next.display()
            ));
        }
        if self.external() {
            msg.push_str("\n\nThis replaces live custom lighting (mode 8). UnSynapsed cannot reconstruct that effect. Close other lighting controllers first.");
        }
        if self.stored.is_some() {
            msg.push_str("\n\nOnly the listed effects will change. Brightness, assignments and other slots stay unchanged.");
        } else {
            msg.push_str("\n\nOnboard profile settings stay unchanged.");
        }
        msg
    }
    fn verify_zones(&self, l: &mut Link) -> Result<()> {
        let mut all = Vec::new();
        for c in &PRODUCTS[&self.pid].controls {
            if let Control::Chroma(tx) = c {
                all.extend(regions(l, *tx)?);
            }
        }
        ensure!(
            all.len() == self.zones.len() && all.iter().all(|c| self.zones.contains(c)),
            "The lighting zones changed. Read controls again."
        );
        Ok(())
    }
}
impl Session {
    /// Only offer a write after reading a complete restorable preset from
    /// every slot-addressed zone. A uniform fallback to Spectrum can be
    /// reviewed without first changing the live effect or its brightness.
    pub fn review_static_color(&mut self, request: StaticColor) -> Result<Plan> {
        let (l, allowed) = self.0.as_mut().context("Read controls first")?;
        let pid = request.pid;
        let slot = request.slot.id;
        ensure!(
            l.pid == pid && StaticColor::capacity(pid).is_some_and(|n| (1..=n).contains(&slot)),
            "No matching lighting slot on this connection"
        );
        onboard::guard(l, self.2)?;
        let (current, mode) = onboard::lighting_key(l, slot)?;
        ensure!(current == request.slot, "The active profile changed");
        let next = Value::Effect(1, request.color);
        let zones = Zone::read(pid, allowed)?;
        let (_, active) = zones
            .first()
            .and_then(|z| z.effect)
            .context("Read live effects first")?;
        ensure!(
            StaticColor::accepts_live(request.color, active),
            "Check the live effect before saving a static color"
        );
        let mut plan = Plan {
            pid,
            zones: zones.iter().copied().map(Zone::control).collect(),
            edits: Vec::new(),
            keyboard: None,
            stored: Some(Box::new(Stored {
                request,
                unit: units::selected(),
                mode,
                live: active,
                approved: false,
            })),
        };
        plan.verify_zones(l)?;
        for z in zones {
            let Some((control @ Control::Effect { mask, .. }, live)) = z.effect else {
                bail!("Read all live effects first")
            };
            ensure!(
                live == active
                    && control.read(l)? == active
                    && effect_control(l, z.tx, z.id)? == control,
                "Live lighting changed. Refresh and review again."
            );
            let previous = control.read_at(l, slot).with_context(|| {
                format!(
                    "Cannot verify {} in slot {slot}. No color was stored",
                    control.label()
                )
            })?;
            ensure!(
                presets::supported_on(pid, mask, next, Some(previous))
                    && presets::supported_on(pid, mask, previous, Some(next)),
                "The existing effect in slot {slot} cannot be restored safely"
            );
            plan.edits.push(Change {
                pid,
                control,
                previous,
                next,
            });
        }
        plan.guard(l, self.2)?;
        ensure!(
            plan.edits.iter().any(|c| c.previous != c.next),
            "Slot {slot} already stores this color."
        );
        Ok(plan)
    }

    pub fn apply_quick_lighting(&mut self, plan: Plan) -> Result<()> {
        ensure!(
            plan.stored.as_ref().is_none_or(|s| s.approved),
            "Review and confirm the onboard color before saving"
        );
        let (mut l, allowed) = self.0.take().context("Read controls first")?;
        let slot = self.2.take();
        ensure!(
            l.pid == plan.pid
                && (scenes::candidate(l.pid)
                    || monochrome(l.pid)
                    || (matrix::supported(l.pid)
                        && matches!(plan.keyboard, Some(Keyboard::Standard(_))))),
            "Wrong lighting connection"
        );
        plan.guard(&mut l, slot)?;
        if let Some(action) = &plan.keyboard {
            return match action {
                Keyboard::Static(frame) => frame.apply(&mut l, &allowed),
                Keyboard::Standard(command) => command.apply(&mut l, &allowed),
            };
        }
        plan.verify_zones(&mut l)?;
        for c in &plan.edits {
            let live = plan.stored.as_ref().map_or(c.previous, |s| s.live);
            ensure!(
                allowed.contains(&(c.control, live)) && c.control.read(&mut l)? == live,
                "Lighting changed since the last read"
            );
            if plan.stored.is_some() {
                ensure!(
                    plan.read(&mut l, c.control)? == c.previous,
                    "Stored lighting changed since review"
                );
            }
            if let Control::Effect { tx, zone, .. } = c.control {
                ensure!(
                    effect_control(&mut l, tx, zone)? == c.control,
                    "Effect list changed"
                );
            }
        }
        let mut attempted = Vec::new();
        let write = (|| -> Result<()> {
            for c in plan.edits.iter().filter(|c| c.previous != c.next) {
                plan.guard(&mut l, slot)?;
                if let Some(stored) = &plan.stored {
                    ensure!(
                        plan.read(&mut l, c.control)? == c.previous
                            && c.control.read(&mut l)? == stored.live,
                        "Stored or live color changed. Review again."
                    );
                }
                attempted.push(*c);
                plan.change(&mut l, c.control, c.previous, c.next)?;
            }
            for c in &plan.edits {
                ensure!(
                    plan.read(&mut l, c.control)? == c.next,
                    "Lighting changed during verification"
                );
            }
            plan.guard(&mut l, slot)
        })();
        if let Err(e) = write {
            let mut uncertain = 0;
            for c in attempted.iter().rev() {
                let restore = (|| -> Result<()> {
                    plan.guard(&mut l, slot)?;
                    let actual = plan.read(&mut l, c.control)?;
                    if actual == c.previous {
                        return Ok(());
                    }
                    ensure!(
                        actual == c.next && !matches!(c.previous, Value::Effect(8, _)),
                        "Previous lighting cannot be restored"
                    );
                    plan.change(&mut l, c.control, c.next, c.previous)
                })();
                uncertain += usize::from(restore.is_err());
            }
            ensure!(
                uncertain == 0,
                "{e:#}. Check lighting on {uncertain} zone settings that could not be restored."
            );
            return Err(e);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const TX: u8 = 0x1f;
    const ZONES: [u8; 2] = [4, 5];
    #[test]
    fn united_lighting_requires_both_live_zones_and_ignores_saved_logo() {
        let mut actual = vec![(
            Control::Brightness {
                zone: 4,
                tx: TX,
                extended: true,
            },
            Value::Brightness(2),
        )];
        for zone in ZONES {
            actual.push((
                Control::Effect {
                    tx: TX,
                    zone,
                    mask: 0x10f,
                },
                Value::Effect(8, [0; 3]),
            ));
            actual.push((Control::Zone { tx: TX, zone }, Value::Brightness(2)));
        }
        let make = |v: &[(Control, Value)]| {
            Plan::build(0xa7, v, Some(12), Some(Value::Effect(1, [0, 255, 0])))
        };
        let plan = make(&actual).unwrap();
        assert_eq!(plan.edits.len(), 4);
        assert!(plan.confirmation().contains("mode 8"));
        assert!(
            plan.edits
                .iter()
                .all(|c| matches!(c.control, Control::Zone { .. } | Control::Effect { .. }))
        );
        actual.remove(2);
        assert!(make(&actual).is_err());
    }
    #[test]
    fn mask_intersection_blocks_unsupported_presets_but_allows_brightness() {
        let rows = ZONES
            .into_iter()
            .flat_map(|zone| {
                [
                    (Control::Zone { tx: TX, zone }, Value::Brightness(2)),
                    (
                        Control::Effect {
                            tx: TX,
                            zone,
                            mask: if zone == 4 { 0x10f } else { 0x102 },
                        },
                        Value::Effect(8, [0; 3]),
                    ),
                ]
            })
            .collect::<Vec<_>>();
        assert!(Plan::build(0xa8, &rows, Some(0), Some(Value::Effect(3, [0; 3]))).is_err());
        assert!(Plan::build(0xa8, &rows, Some(0), None).is_ok());
        assert!(Plan::build(0xa9, &rows, Some(0), None).is_err());
        assert!(Plan::build(0xa8, &rows, Some(2), None).is_err());
    }
}
