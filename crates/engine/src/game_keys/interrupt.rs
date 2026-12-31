//! The active mapping handler in the 02EB task module applies interrupt
//! keys to macros and Dynamic Keystroke, even though the firmware advertises
//! neither interruption table. Keep the profile setting out of Tuning.
use super::*;
use crate::{
    catalog::onboard::actuation::{
        self,
        behavior::{self, Interrupt},
    },
    product::Preferences,
};

pub const FIELD: &str = "Customize\u{1f}Macro & Keystroke Interruption\u{1f}Local keys";
const TITLE: &str = "Macro & Keystroke Interruption";

pub fn supported(pid: u16) -> bool {
    pad::supported(pid)
        && !behavior::interrupts(pid)
        && crate::panels::for_tab(pid, "Customize")
            .iter()
            .any(|f| f.title == TITLE)
}

pub fn keys(p: &Product) -> BTreeMap<u8, &str> {
    p.layout()
        .buttons
        .iter()
        .filter(|b| depth::original(p, b).is_ok())
        .filter_map(|b| Some((depth::sensor(p, b)?, b.label.as_str())))
        .collect()
}

pub fn validate(p: &Product, rule: &Interrupt) -> Result<()> {
    ensure!(
        supported(p.pid) && !p.bluetooth && p.pid == p.model,
        "Unsupported local switch"
    );
    rule.validate_keys(&keys(p))
}

pub fn read(p: &Product, prefs: &Preferences) -> Option<Interrupt> {
    if !supported(p.pid) {
        return None;
    }
    if let Some(Preference::LocalInterrupt(i)) = prefs.get(FIELD) {
        return Some(i.clone());
    }
    // Older releases saved Any as a generic choice. Never interpret a
    // missing dedicated-key list as permission to watch every switch.
    let field = |label| prefs.get(&preference_key("Customize", TITLE, label));
    if let (Some(Preference::Toggle(enabled)), Some(Preference::Choice(s))) =
        (field("Enabled"), field("Interruption"))
        && s == "Any"
    {
        Some(Interrupt {
            enabled: *enabled,
            ..Default::default()
        })
    } else {
        None
    }
}

pub fn save(p: &Product, prefs: &mut Preferences, rule: Interrupt) -> Result<()> {
    validate(p, &rule)?;
    for label in ["Enabled", "Interruption"] {
        prefs.remove(&preference_key("Customize", TITLE, label));
    }
    prefs.insert(FIELD.to_string(), Preference::LocalInterrupt(rule));
    Ok(())
}

/// Switch address, its normal keyboard usage and the local make point.
/// Dedicated selections are physical keys even when their outputs change.
pub fn selected(p: &Product, prefs: &Preferences) -> Result<Vec<(u8, u8, u8)>> {
    let Some(rule) = read(p, prefs).filter(|s| s.enabled) else {
        return Ok(vec![]);
    };
    validate(p, &rule)?;
    let tuning = actuation::Tuning::local(p, prefs);
    let mut switches = BTreeSet::new();
    let mut result = vec![];
    for b in &p.layout().buttons {
        if let (Some(scan), Ok(usage)) = (depth::sensor(p, b), depth::original(p, b))
            && (!rule.dedicated || rule.keys.contains(&scan))
        {
            ensure!(switches.insert(scan), "Duplicate dynamic switch");
            let point = tuning
                .keys
                .get(&b.id)
                .and_then(|k| k.point)
                .unwrap_or_else(|| actuation::standard(p.model));
            ensure!(
                (1..=actuation::maximum(p.model)).contains(&point),
                "Choose a valid actuation point"
            );
            result.push((scan, usage, point));
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::PRODUCTS;

    #[test]
    fn mapping_only_interruptions_do_not_enable_a_firmware_table() -> Result<()> {
        let p = &PRODUCTS[&0x2eb];
        let mut prefs = Preferences::default();
        let rows = keys(p);
        assert!(rows.len() >= 8, "{rows:?}");
        let key = *rows.keys().next().unwrap();
        let mut rule = Interrupt {
            enabled: true,
            dedicated: true,
            keys: vec![key],
        };
        save(p, &mut prefs, rule.clone())?;
        assert_eq!(selected(p, &prefs)?.len(), 1);
        assert!(actuation::Tuning::local(p, &prefs).interruption.is_none());
        assert!(rule.validate(p.pid, &rows).is_err());
        assert!(validate(&PRODUCTS[&719], &rule).is_err());
        for ids in [
            vec![key, key],
            vec![],
            vec![0],
            rows.keys().take(5).copied().collect(),
        ] {
            rule.keys = ids;
            assert!(save(p, &mut prefs, rule.clone()).is_err());
            assert_eq!(selected(p, &prefs)?.len(), 1);
        }
        save(
            p,
            &mut prefs,
            Interrupt {
                enabled: true,
                ..Default::default()
            },
        )?;
        assert_eq!(selected(p, &prefs)?.len(), rows.len());
        for p in PRODUCTS.values().filter(|p| supported(p.pid)) {
            assert!(!behavior::interrupts(p.pid) && !keys(p).is_empty());
            assert_eq!(p.pid, 0x2eb);
        }
        Ok(())
    }
}
