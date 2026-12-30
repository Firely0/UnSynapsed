//! Missing and invalid repeat rates across both Synapse profile readers.

use super::fixtures::{doc, example};
use super::*;
use serde_json::json;

fn profile() -> Value {
    let mut data = example();
    data["sidePanelMappings"] = json!({});
    data["mappings"] = json!([
        {"inputID":"ScrollButton","outputType":"keyboardGroup",
         "keyboardGroup":{"key":{"pageID":7,"HID":4,"flag":0},"modifiers":[],"turboMode":{"isTurbo":true}}},
        {"inputID":"ScrollLeft","outputType":"mouseGroup",
         "mouseGroup":{"mouseAssignment":"RepeatScrollRight"}},
        {"inputID":"RepeatScrollRight","outputType":"mouseGroup",
         "mouseGroup":{"mouseAssignment":"ScrollLeft","turboMode":{"isTurbo":true,"keysPerSecond":"50"}}},
        {"inputID":"RightClick","outputType":"mouseGroup",
         "mouseGroup":{"mouseAssignment":"ScrollUp","turboMode":{"isTurbo":true}}},
        {"inputID":"RepeatScrollLeft","isHyperShift":true,"outputType":"mouseGroup",
         "mouseGroup":{"mouseAssignment":"ScrollRight"}}
    ]);
    data
}

fn records(pid: u16, data: &Value) -> [Value; 2] {
    let base = format!("/account/devices/{pid}/profiles/");
    [
        json!({"path":base,"common":{"itemsMap":{"id":true}}}),
        doc(&format!("{base}id"), data.clone()),
    ]
}

fn both(data: Value, counts: (usize, usize)) -> Result<(Batch<'static>, Batch<'static>)> {
    let mut generic = Batch::new(&Library::default(), &Default::default());
    let p = &crate::catalog::PRODUCTS[&0x8f];
    let totals = merge_buttons(p, &records(p.pid, &data), &[], &mut generic)?;
    assert_eq!((totals.imported, totals.skipped), counts);
    let mut dedicated = Batch::new(&Library::default(), &Default::default());
    merge_dedicated(&records(WIRED, &data), &[], &mut dedicated)?;
    Ok((generic, dedicated))
}

#[test]
fn nested_missing_rate_matches_explicit_seven_and_explains_the_default() -> Result<()> {
    let p = &crate::catalog::PRODUCTS[&0x8f];
    for explicit in [false, true] {
        let mut data = profile();
        if explicit {
            data["mappings"][0]["keyboardGroup"]["turboMode"]["keysPerSecond"] = json!(7);
        }
        let (generic, dedicated) = both(data, (5, 0))?;
        let layers = &generic.out.products[&p.model].entries["First"];
        assert_eq!(dedicated.accepted, 1);
        assert_eq!(dedicated.out.profiles.len(), 1);
        let note = "First · Button ScrollButton · Keyboard Turbo rate missing. Using 7 per second.";
        for batch in [&generic, &dedicated] {
            assert_eq!(
                batch.warnings.iter().filter(|n| *n == note).count(),
                usize::from(!explicit),
                "{:?}",
                batch.warnings
            );
        }
        for (layer, switch, command) in [
            (0, 3, [13, 4, 0, 4, 0, 142, 0]),
            (0, 52, [14, 3, 105, 0, 142, 0, 0]),
            (0, 53, [14, 3, 104, 0, 20, 0, 0]),
            (0, 2, [14, 3, 9, 0, 142, 0, 0]),
            (1, 52, [1, 1, 105, 0, 0, 0, 0]),
        ] {
            let button = p
                .layout()
                .buttons
                .iter()
                .find(|b| crate::catalog::buttons::physical(p, &b.input, &b.view) == Some(switch))
                .unwrap();
            let binding = &layers[layer][&button.id].binding;
            assert_eq!(binding.encode()?, command);
            assert_eq!(Binding::from_report(&command).as_ref(), Some(binding));
            let key = u16::from(switch) + 256 * layer as u16;
            assert_eq!(dedicated.out.profiles[0].maps[&key].encode()?, command);
        }
    }
    Ok(())
}

#[test]
fn bad_explicit_rate_preserves_rollback_and_never_gets_a_default() -> Result<()> {
    for (rate, reason) in [
        (json!(null), "Invalid turbo rate"),
        (json!(""), "Invalid turbo rate"),
        (json!("7Hz"), "Invalid turbo rate"),
        (json!(1.5), "Invalid turbo rate"),
        (json!(0), "Turbo rate out of range"),
        (json!(-1), "Turbo rate out of range"),
        (json!("256"), "Turbo rate out of range"),
    ] {
        let mut data = profile();
        data["mappings"][0]["keyboardGroup"]["turboMode"]["keysPerSecond"] = rate;
        let (generic, dedicated) = both(data, (4, 1))?;
        assert_eq!(generic.accepted, 1);
        assert_eq!(dedicated.accepted, 0);
        assert!(dedicated.out.profiles.is_empty());
        for batch in [&generic, &dedicated] {
            assert!(
                batch
                    .warnings
                    .iter()
                    .any(|n| n.contains(reason) && n.contains("ScrollButton"))
            );
            assert!(!batch.warnings.iter().any(|n| n.contains("Using 7")));
        }
    }
    Ok(())
}

#[test]
fn missing_rate_default_does_not_extend_to_flat_or_mixed_schemas() -> Result<()> {
    for mode in [
        json!({"isTurbo":true}),
        json!({"turboMode":{"isTurboEnabled":true}}),
        json!({"turboMode":{"isTurbo":"true"}}),
        json!({"turboMode":{"isTurbo":true},"keysPerSecond":20}),
        json!({"turboMode":{"isTurbo":true,"isTurboEnabled":false}}),
    ] {
        let mut data = profile();
        let mut k = mode;
        k["key"] = json!("KEY_A");
        data["mappings"][0]["keyboardGroup"] = k;
        let (generic, dedicated) = both(data, (4, 1))?;
        for batch in [&generic, &dedicated] {
            assert!(
                batch
                    .warnings
                    .iter()
                    .any(|n| n.contains("Missing turbo rate"))
            );
        }
    }
    Ok(())
}
