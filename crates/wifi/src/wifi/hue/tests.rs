use super::*;

const ID: &str = "3ae93948-7d1a-4d5d-ad56-42b8e755d54e";

fn fixture(dimming: &str) -> Result<Light> {
    let body = format!(
        r#"{{"data":[{{"id":"{ID}","type":"light","metadata":{{"name":"Desk"}},"on":{{"on":true}}{dimming}}}],"errors":[]}}"#
    );
    decode::<Resource>(body.as_bytes())?
        .remove(0)
        .light([0; 32])
}

#[test]
fn power_dimming_and_integer_limits_are_independent() {
    let mut light = fixture(r#","dimming":{"brightness":49.8,"min_dim_level":2.3}"#).unwrap();
    assert_eq!((light.brightness, light.minimum), (Some(50), 3));
    assert_eq!(
        Edit::Power(false).body(&light).unwrap(),
        r#"{"on":{"on":false}}"#
    );
    assert_eq!(
        Edit::Brightness(3).body(&light).unwrap(),
        r#"{"dimming":{"brightness":3}}"#
    );
    assert!(
        Edit::Brightness(50)
            .confirmed(&fixture(r#","dimming":{"brightness":49}"#).unwrap(), &light)
    );
    for invalid in [0, 1, 2, 50, 101] {
        assert!(Edit::Brightness(invalid).body(&light).is_err());
    }
    light.on = false;
    assert!(Edit::Brightness(80).body(&light).is_err());
    assert!(Edit::Power(false).body(&light).is_err());
    let plain = fixture("").unwrap();
    assert_eq!(plain.brightness, None);
    assert!(Edit::Brightness(80).body(&plain).is_err());
    assert!(fixture(r#","dimming":{"brightness":100.2}"#).is_err());
}

#[test]
fn rejects_untrusted_paths_and_any_bridge_reported_error() {
    assert!(valid_id(ID));
    for invalid in [
        "",
        "../bridge",
        "3ae93948-7d1a-4d5d-ad56-42b8e755d54/",
        "3ae93948-7d1a-4d5d-ad56-42b8e755d5\r\n",
    ] {
        assert!(!valid_id(invalid));
    }
    for body in [r#"{"data":[]}"#, r#"{"data":[],"errors":[{}]}"#] {
        assert!(decode::<Resource>(body.as_bytes()).is_err());
    }
}

#[test]
fn registration_requires_one_success_and_never_echoes_the_key() {
    let sample = "0123456789abcdef-ABCDE0123456789abcdef";
    let success = format!(r#"[{{"success":{{"username":"{sample}"}}}}]"#);
    assert_eq!(
        &**registration(success.as_bytes()).unwrap().username,
        sample
    );
    let bad = success.replace("success", "unknown");
    assert!(
        !registration(bad.as_bytes())
            .err()
            .unwrap()
            .to_string()
            .contains(sample)
    );
    assert!(!valid_key(&format!("{sample}\r\n")));
    let denied = br#"[{"error":{"type":101,"description":"link button not pressed"}}]"#;
    assert!(
        registration(denied)
            .err()
            .unwrap()
            .to_string()
            .contains("button")
    );
}

#[test]
fn stale_state_wrong_acknowledgement_and_a_lost_reply_stop_the_edit() {
    let light = fixture("").unwrap();
    let mut off = light.clone();
    off.on = false;
    let edit = Edit::Power(false);
    assert!(change(&light, edit, || Ok(off.clone()), |_| panic!("stale write")).is_err());
    for ack in [
        vec![],
        vec![Changed {
            rid: ID.to_string(),
            rtype: "grouped_light".into(),
        }],
        vec![Changed {
            rid: "wrong".into(),
            rtype: "light".into(),
        }],
    ] {
        assert!(change(&light, edit, || Ok(light.clone()), |_| Ok(ack)).is_err());
    }
    let mut writes = 0;
    assert!(
        change(
            &light,
            edit,
            || Ok(light.clone()),
            |_| {
                writes += 1;
                bail!("lost acknowledgement")
            }
        )
        .is_err()
    );
    assert_eq!(writes, 1);
    let mut readings = [light.clone(), off.clone()].into_iter();
    let confirmed = change(
        &light,
        edit,
        || Ok(readings.next().unwrap()),
        |body| {
            assert_eq!(body, r#"{"on":{"on":false}}"#);
            decode(
                format!(r#"{{"errors":[],"data":[{{"rid":"{ID}","rtype":"light"}}]}}"#).as_bytes(),
            )
        },
    )
    .unwrap();
    assert_eq!(confirmed, off);
}

#[test]
fn streaming_key_is_optional_and_exact() {
    let response = |k: &str| {
        registration(
            format!(r#"[{{"success":{{"username":"aaaaaaaaaaaaaaaa","clientkey":"{k}"}}}}]"#)
                .as_bytes(),
        )
    };
    let r = response(&"3c".repeat(16)).unwrap();
    assert_eq!(&**r.client.as_ref().unwrap(), &[60; 16]);
    for raw in ["x".repeat(32), "3c".repeat(15), "01".repeat(17)] {
        let e = response(&raw).err().unwrap();
        assert!(!e.to_string().contains(&raw));
    }
}

#[test]
fn a_small_white_adjustment_waits_for_a_new_reading_without_repeating_the_write() -> Result<()> {
    let white = |mirek| {
        fixture(&format!(
            r#","color_temperature":{{"mirek_valid":true,"mirek":{mirek},"mirek_schema":{{"mirek_minimum":160,"mirek_maximum":450}}}}"#
        ))
    };
    let before = white(300)?;
    let edit = Edit::Temperature(301);
    let mut stale = before.clone();
    stale.name = "Renamed".into();
    assert!(!edit.confirmed(&before, &stale));
    assert!(edit.confirmed(&before, &white(302)?));
    let after = white(301)?;
    let mut reads = [before.clone(), stale, after.clone()].into_iter();
    let mut writes = 0;
    let confirmed = change(
        &before,
        edit,
        || Ok(reads.next().unwrap()),
        |_| {
            writes += 1;
            Ok(vec![Changed {
                rid: ID.into(),
                rtype: "light".into(),
            }])
        },
    )?;
    assert_eq!(writes, 1);
    assert_eq!(confirmed, after);
    Ok(())
}

#[test]
fn xy_tolerance_requires_a_new_color_or_a_confirmed_switch_out_of_white() -> Result<()> {
    let white = fixture(
        r#","color_temperature":{"mirek_valid":true,"mirek":300,"mirek_schema":{"mirek_minimum":160,"mirek_maximum":450}},"color":{"xy":{"x":0.48,"y":0.4}}"#,
    )?;
    let color =
        fixture(r#","color_temperature":{"mirek_valid":false},"color":{"xy":{"x":0.48,"y":0.4}}"#)?;
    let plain = fixture(r#","color":{"xy":{"x":0.48,"y":0.4}}"#)?;
    let same_xy = Edit::Color(color.color.unwrap().xy);
    assert!(same_xy.body(&white).is_ok());
    assert!(same_xy.body(&plain).is_err());
    assert!(!same_xy.confirmed(&white, &white));
    assert!(!same_xy.confirmed(&white, &plain));
    assert!(same_xy.confirmed(&white, &color));
    let nearby = Edit::Color(Xy { x: 0.481, y: 0.4 });
    let changed = fixture(r#","color":{"xy":{"x":0.4812,"y":0.4}}"#)?;
    assert!(nearby.body(&plain).is_ok());
    assert!(!nearby.confirmed(&plain, &plain));
    assert!(nearby.confirmed(&plain, &changed));
    let invalid = fixture(r#","color":{"xy":{"x":0.48,"y":0.0}}"#)?;
    assert!(!Edit::Color(Xy { x: 0.48, y: 0.001 }).confirmed(&plain, &invalid));
    Ok(())
}

#[test]
fn color_and_white_changes_use_the_advertised_resource() {
    let l = fixture(r#","color_temperature":{"mirek_valid":true,"mirek":300,"mirek_schema":{"mirek_minimum":160,"mirek_maximum":450}},"color":{"xy":{"x":0.48,"y":0.4},"gamut":{"red":{"x":0.68,"y":0.32},"green":{"x":0.2,"y":0.7},"blue":{"x":0.13,"y":0.05}}}"#).unwrap();
    assert_eq!(l.temperature(), Some((Some(3333), 2222..=6250)));
    assert!(l.temperature_changed(5100));
    assert!(!l.temperature_changed(3333));
    assert_eq!(
        Edit::Temperature(301).body(&l).unwrap(),
        r#"{"color_temperature":{"mirek":301}}"#
    );
    assert!(Edit::Temperature(600).body(&l).is_err());
    let p = l.color.unwrap().target([255, 0, 0]).unwrap();
    assert!(l.color_changed([255, 0, 0]));
    assert!(Edit::Color(p).body(&l).unwrap().contains(r#""xy""#));
    assert!(Edit::Color(Xy { x: 0.9, y: 0.9 }).body(&l).is_err());
    let plain = fixture("").unwrap();
    assert!(Edit::Color(p).body(&plain).is_err());
    assert!(Edit::Temperature(300).body(&plain).is_err());
}
