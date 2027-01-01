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

#[test]
fn an_expired_read_does_not_take_a_queued_fragment() -> Result<()> {
    let (local, remote) = UnixDatagram::pair()?;
    remote.send(&[1, 2, 3])?;
    {
        let _expired = deadline::until(Instant::now());
        assert!(next(&local, Family::Pod, &Default::default(), true).is_err());
    }
    assert_eq!(
        next(&local, Family::Pod, &Default::default(), true)?.unwrap(),
        [1, 2, 3]
    );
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
#[test]
fn wayland_inputs_match_the_current_adapter_and_device_together() {
    let device = "/org/bluez/hci0/dev_11_22_33_44_55_66";
    let adapter = "/org/bluez/hci0";
    let unit = Unit::paired(0xe9, device.as_bytes());
    let mut props = ManagedObjects::new();
    let string = |text: &str| OwnedVariant::try_from(Variant::from(text.to_string())).unwrap();
    obj(
        &mut props,
        adapter,
        "org.bluez.Adapter1",
        HashMap::from([("Address".to_string(), string("AA:BB:CC:DD:EE:FF"))]),
    );
    let current = |properties: &mut ManagedObjects, connected: bool| {
        obj(
            properties,
            device,
            DEVICE,
            HashMap::from([
                ("Address".into(), string("11:22:33:44:55:66")),
                (
                    "Adapter".into(),
                    OwnedVariant::try_from(Variant::from(Path::try_from(adapter).unwrap()))
                        .unwrap(),
                ),
                ("Connected".into(), connected.into()),
                ("Paired".into(), true.into()),
                ("ServicesResolved".into(), true.into()),
            ]),
        );
    };
    current(&mut props, true);
    let mut tree = Tree(props);
    assert!(InputPeer::resolve(&tree, unit).is_none());
    obj(
        &mut tree.0,
        "/s",
        SERVICE,
        HashMap::from([
            ("UUID".into(), string(&uuid(Family::Rz30.ids()[0]))),
            (
                "Device".into(),
                OwnedVariant::try_from(Variant::from(Path::try_from(device).unwrap())).unwrap(),
            ),
        ]),
    );
    let input = InputPeer::resolve(&tree, unit).unwrap();
    assert_eq!(input.vendor, 0x1532);
    assert!(input.matches("aa:bb:cc:dd:ee:ff\n", "11:22:33:44:55:66\n"));
    assert!(!input.matches("aa:bb:cc:dd:ee:fe", "11:22:33:44:55:66"));
    assert!(!input.matches("aa:bb:cc:dd:ee:ff", "11:22:33:44:55:67"));
    assert!(!input.matches("11:22:33:44:55:66", "aa:bb:cc:dd:ee:ff"));
    assert!(!input.matches("", "11:22:33:44:55:66"));
    let fs = tempfile::tempdir().unwrap();
    let raw = fs.path().join("0005:1532:00E9.001A");
    let node = raw.join("input/input12");
    let event = node.join("event8");
    std::fs::create_dir_all(&event).unwrap();
    let save = |key: &str, value: &str| std::fs::write(node.join(key), value).unwrap();
    assert!(input.hid(&event).is_none());
    save("phys", "aa:bb:cc:dd:ee:ff\n");
    save("uniq", "11:22:33:44:55:66\n");
    assert_eq!(input.hid(&event), Some(raw.as_path()));
    save("uniq", "11:22:33:44:55:67\n");
    assert!(input.hid(&event).is_none());
    save("uniq", "11:22:33:44:55:66\n");
    for id in [
        "0005:1532:00A9.001A",
        "0005:1234:00E9.001A",
        "0003:1532:00E9.001A",
        "0005:1532:00E9.bogus",
    ] {
        let other = fs.path().join(id);
        std::fs::rename(&raw, &other).unwrap();
        assert!(input.hid(&other.join("input/input12/event8")).is_none());
        std::fs::rename(&other, &raw).unwrap();
    }
    assert!(InputPeer::resolve(&tree, Unit::paired(0xe9, b"other")).is_none());
    assert!(InputPeer::resolve(&tree, Unit::paired(0xe7, device.as_bytes())).is_none());
    assert!(InputPeer::resolve(&tree, Unit::new(0xe9, device.as_bytes(), 0)).is_none());
    let identify = |tree: &mut Tree, alias: &str| {
        let path = Path::try_from(device).unwrap();
        let props = tree
            .0
            .get_mut(&path)
            .unwrap()
            .iter_mut()
            .find(|(name, _)| name.as_str() == DEVICE)
            .unwrap()
            .1;
        props.insert("Modalias".into(), string(alias));
        InputPeer::resolve(tree, unit)
    };
    assert_eq!(
        identify(&mut tree, "usb:v1532p00E9d0001").unwrap().vendor,
        0x1532
    );
    let bt = fs.path().join("0005:068E:00E9.001A");
    std::fs::rename(&raw, &bt).unwrap();
    let alt = bt.join("input/input12/event8");
    assert!(input.hid(&alt).is_none());
    for alias in ["bluetooth:v068Ep00E9d0001", "usb:v068Ep00E9d0001"] {
        let peer = identify(&mut tree, alias).unwrap();
        assert_eq!(peer.vendor, 0x068e);
        assert_eq!(peer.hid(&alt), Some(bt.as_path()));
        assert!(peer.hid(&event).is_none());
    }
    for alias in [
        "usb:v0000p00E9d0001",
        "bluetooth:v1532p00E9d0001",
        "usb:v068Ep00ECd0001",
        "usb:v068Ep00E9d001",
        "usb:v068Ep00E9d0001_",
        "usb:v068Ep00E9d+000",
        "bluetooth:v068Ep00E9d000Z",
        "usb:v068Ep00E9",
        "",
    ] {
        assert!(identify(&mut tree, alias).is_none(), "{alias}");
    }
    current(&mut tree.0, false);
    assert!(InputPeer::resolve(&tree, unit).is_none());
}
fn service(objects: &mut ManagedObjects, path: &str, device: &str) {
    obj(
        objects,
        path,
        SERVICE,
        HashMap::from([
            (
                "Device".to_string(),
                OwnedVariant::try_from(Variant::from(Path::try_from(device).unwrap())).unwrap(),
            ),
            (
                "UUID".to_string(),
                OwnedVariant::try_from(Variant::from(uuid(Family::Pod.ids()[0]))).unwrap(),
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
    assert!(tree.active(&path, Family::Pod));
    assert!(!tree.active(&path, Family::Kitty));
    assert!(!tree.active(&Path::try_from("/nearby").unwrap(), Family::Pod));
    let svc = Family::Pod.ids()[0];
    assert!(tree.child(&path, SERVICE, svc).is_ok());
    service(&mut tree.0, "/paired/c", "/paired");
    assert!(tree.child(&path, SERVICE, svc).is_err());
    assert!(!tree.active(&path, Family::Pod));
}

#[test]
fn a_nonblocking_notification_socket_waits_for_a_packet_but_rejects_a_hangup() -> Result<()> {
    let (local, remote) = UnixDatagram::pair()?;
    local.set_nonblocking(true)?;
    assert!(!readable(&local, Duration::from_millis(1))?);
    remote.send(&[1, 2, 3])?;
    assert!(readable(&local, Duration::from_millis(1))?);
    assert_eq!(
        next(&local, Family::Pod, &Default::default(), true)?.unwrap(),
        [1, 2, 3]
    );

    use std::io::Write;
    let (local, mut remote) = std::os::unix::net::UnixStream::pair()?;
    remote.write_all(&[1, 2, 3])?;
    drop(remote);
    assert!(readable(&local, Duration::from_millis(1)).is_err());
    Ok(())
}

#[test]
fn a_hung_up_private_stream_cannot_be_reused_after_reconnection() -> Result<()> {
    let (local, remote) = std::os::unix::net::UnixStream::pair()?;
    assert!(!pending(&local)?);
    drop(remote);
    assert!(pending(&local).is_err());
    Ok(())
}

#[test]
fn checking_a_numbered_socket_never_takes_its_notifications_or_ignores_disconnect() -> Result<()> {
    use std::io::{Read, Write};
    use units::Scope;
    let (mut local, mut remote) = std::os::unix::net::UnixStream::pair()?;
    let check = local.try_clone()?;
    let unit = Unit::paired(0xe9, b"linux test stream");
    let owner = Scope::Device(unit).run(|| {
        numbered::Subscription::new(unit, "notify", move || pending(&check).is_ok()).unwrap()
    });
    remote.write_all(&[9])?;
    let primary = Scope::primary();
    let Scope::Primary(pids) = &primary else {
        unreachable!()
    };
    pids.write().unwrap().insert(unit.pid);
    primary.run(|| {
        assert!(matches!(
            numbered::verified(unit, "notify", || Ok(())),
            Some(Ok(()))
        ));
        let mut buf = [0];
        local.read_exact(&mut buf)?;
        assert_eq!(buf, [9]);
        drop(remote);
        assert!(!owner.current());
        assert!(matches!(
            numbered::verified(unit, "notify", || Ok(())),
            Some(Err(_))
        ));
        Ok(())
    })
}

#[test]
fn retaining_a_numbered_editor_requires_its_own_acquired_notification_stream() -> Result<()> {
    let parent = Path::try_from("/peer")?;
    let mut objects = ManagedObjects::new();
    service(&mut objects, "/peer/service", "/peer");
    service(&mut objects, "/other/service", "/other");
    let stream = |path: &str, acquired: bool| -> Props {
        HashMap::from([
            (
                "Service".to_string(),
                OwnedVariant::try_from(Variant::from(Path::try_from(path).unwrap())).unwrap(),
            ),
            (
                "UUID".to_string(),
                OwnedVariant::try_from(Variant::from(uuid(Family::Pod.ids()[2]))).unwrap(),
            ),
            ("NotifyAcquired".to_string(), acquired.into()),
        ])
    };
    obj(
        &mut objects,
        "/other/service/rx",
        CHARACTERISTIC,
        stream("/other/service", true),
    );
    let mut tree = Tree(objects);
    assert!(tree.acquired(&parent, Family::Pod).is_err());
    for acquired in [false, true, false] {
        obj(
            &mut tree.0,
            "/peer/service/rx",
            CHARACTERISTIC,
            stream("/peer/service", acquired),
        );
        assert_eq!(tree.acquired(&parent, Family::Pod)?, acquired);
    }
    obj(
        &mut tree.0,
        "/peer/service/second",
        CHARACTERISTIC,
        stream("/peer/service", true),
    );
    assert!(tree.acquired(&parent, Family::Pod).is_err());
    Ok(())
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
