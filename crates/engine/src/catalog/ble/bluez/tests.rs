use super::*;
#[test]
fn asynchronous_headset_events_do_not_steal_a_response() -> Result<()> {
    let (local, remote) = UnixDatagram::pair()?;
    remote.send(&[2, 2, 1, 57])?;
    assert_eq!(
        next(&local, Family::Kitty, &Default::default(), false)?,
        None
    );
    remote.send(&[2, 2, 1, 56])?;
    remote.send(&[3, 1, 2, 5, 0x62])?;
    assert_eq!(
        next(&local, Family::Kitty, &Default::default(), true)?.unwrap(),
        [3, 1, 2, 5, 0x62]
    );
    remote.send(&[1; 513])?;
    assert!(next(&local, Family::Pod, &Default::default(), true).is_err());
    Ok(())
}

fn obj(objects: &mut ManagedObjects, path: &str, kind: &str, attrs: Props) {
    objects
        .entry(Path::try_from(path).unwrap())
        .or_default()
        .insert(
            zbus::names::OwnedInterfaceName::try_from(kind).unwrap(),
            attrs,
        );
}
fn service(objects: &mut ManagedObjects, path: &str, device: &str) {
    obj(
        objects,
        path,
        SERVICE,
        HashMap::from([
            (
                "Device".to_string(),
                OwnedValue::try_from(Variant::from(Path::try_from(device).unwrap())).unwrap(),
            ),
            (
                "UUID".to_string(),
                OwnedValue::try_from(Variant::from(uuid(Family::Pod.ids()[0]))).unwrap(),
            ),
        ]),
    );
}
#[test]
fn require_the_correct_parent_and_an_unambiguous_service() {
    let mut o = ManagedObjects::new();
    for (dev, paired) in [("/paired", true), ("/nearby", false)] {
        obj(
            &mut o,
            dev,
            DEVICE,
            HashMap::from([
                ("Paired".to_string(), paired.into()),
                ("Connected".to_string(), true.into()),
                ("ServicesResolved".to_string(), true.into()),
            ]),
        );
    }
    service(&mut o, "/nearby/a", "/nearby");
    let mut tree = Tree(o);
    assert!(tree.routes(None).is_empty());
    service(&mut tree.0, "/paired/b", "/paired");
    let path = Path::try_from("/paired").unwrap();
    assert_eq!(tree.routes(None), vec![(Family::Pod, path.clone())]);
    assert!(tree.routes(Some(Family::Kitty)).is_empty());
    let svc = Family::Pod.ids()[0];
    assert!(tree.child(&path, SERVICE, svc).is_ok());
    service(&mut tree.0, "/paired/c", "/paired");
    assert!(tree.child(&path, SERVICE, svc).is_err());
}

#[test]
fn first_status_is_handled_on_either_side_of_the_initial_request() -> Result<()> {
    let (local, remote) = UnixDatagram::pair()?;
    let startup = protocol30::StartupStatus::default();
    let greeting = [1, 0, 0, 0, 0, 0, 0, 3];
    let reply = [2, 1, 0, 0, 0, 0, 0, 2];
    for before in [true, false] {
        startup.subscribe(0xe9);
        remote.send(&greeting)?;
        if before {
            assert!(next(&local, Family::Rz30, &startup, false)?.is_none());
        }
        remote.send(&reply)?;
        assert_eq!(next(&local, Family::Rz30, &startup, true)?.unwrap(), reply);
        remote.send(&greeting)?;
        assert_eq!(
            next(&local, Family::Rz30, &startup, false)?.unwrap(),
            greeting
        );
    }
    Ok(())
}
