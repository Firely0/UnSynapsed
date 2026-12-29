use super::{
    super::tests::{mock, surround},
    *,
};
use std::cell::{Cell, RefCell};

struct Fake {
    sinks: RefCell<Vec<p::SinkInfo>>,
    live: RefCell<Vec<Entry>>,
    writes: RefCell<Vec<(u32, u32)>>,
    edits: Cell<usize>,
    lost: Cell<bool>,
    gap: Cell<bool>,
}

fn app(index: u32, sink: u32) -> Entry {
    Entry {
        id: Identity {
            index,
            serial: index as u64,
            client: 17,
            client_serial: 17,
            pid: 999,
            binary: "player".into(),
        },
        sink,
        gain: Gain::read(
            false,
            "front-left,front-right",
            &serde_json::json!({
                "front-left":{"value":32768},
                "front-right":{"value":16384},
            }),
        ),
    }
}

impl Fake {
    fn new() -> Self {
        Self {
            sinks: RefCell::new(vec![
                mock(1, "alsa_output.a"),
                mock(2, "alsa_output.b"),
                surround(),
                mock(4, "filter.output"),
            ]),
            live: RefCell::new(vec![app(21, 1), app(22, 2), app(23, 8), app(24, 4)]),
            writes: RefCell::new(vec![]),
            edits: Cell::new(0),
            lost: Cell::new(false),
            gap: Cell::new(false),
        }
    }
}

impl Mixer for Fake {
    fn list(&self, _: Instant) -> Result<Listing> {
        let entries = if self.gap.replace(false) {
            vec![]
        } else {
            self.live.borrow().clone()
        };
        Ok(Listing {
            graph: Graph {
                sinks: self.sinks.borrow().clone(),
                default: None,
            },
            entries,
        })
    }
    fn write(&self, _: Instant, index: u32, action: Action<'_>) -> Result<()> {
        let mut live = self.live.borrow_mut();
        let stream = live.iter_mut().find(|e| e.id.index == index).unwrap();
        match action {
            Action::Move(sink) => {
                self.writes.borrow_mut().push((index, sink));
                stream.sink = sink;
            }
            Action::Volume(values) => {
                self.edits.set(self.edits.get() + 1);
                stream.gain = Gain::read(
                    stream.gain.muted,
                    "front-left,front-right",
                    &serde_json::json!({
                        "front-left":{"value":values[0]},
                        "front-right":{"value":values[1]},
                    }),
                );
            }
            Action::Mute(muted) => {
                self.edits.set(self.edits.get() + 1);
                stream.gain.muted = muted;
            }
        }
        if self.lost.replace(false) {
            self.gap.set(matches!(action, Action::Move(_)));
            bail!("Lost acknowledgement while relinking")
        }
        Ok(())
    }
}

fn live_bus() -> Shared {
    let bus = Shared::new(Mix::default());
    bus.opened.store(true, Ordering::Release);
    bus
}

#[test]
fn refresh_is_explicit_single_flight_and_accepts_only_an_offered_change() {
    let routes = StreamRoutes::default();
    assert!(!routes.available());
    assert!(!routes.refresh());
    let (tx, rx) = mpsc::sync_channel(1);
    let key = StreamKey(34);
    let mut state = routes.0.lock().unwrap();
    state.sender = Some(tx);
    state.rows.push(AppStream {
        key,
        label: "player".into(),
        routed: false,
        volume: Some(50),
        muted: false,
    });
    drop(state);
    assert!(routes.available());
    assert!(rx.try_recv().is_err());
    assert!(!routes.set(StreamKey(11), true));
    assert!(!routes.set(key, false));
    assert!(!routes.mute(key, false));
    assert!(!routes.volume(key, 0));
    assert!(!routes.volume(key, 50));
    assert!(!routes.volume(key, 101));
    routes.0.lock().unwrap().rows[0].volume = None;
    assert!(!routes.mute(key, true));
    assert!(!routes.volume(key, 1));
    assert!(routes.set(key, true));
    assert!(routes.snapshot().1);
    assert!(!routes.refresh());
    assert!(!routes.mute(key, true));
    assert!(matches!(rx.try_recv(),Ok(Request::Set(k,true)) if k==key));
    let bus = live_bus();
    drop(Attached {
        routes: &routes,
        bus: &bus,
    });
    assert!(!bus.opened.load(Ordering::Acquire));
    assert_eq!(routes.snapshot(), (vec![], false, None));
    assert!(!routes.available());
    assert!(!routes.refresh());
}

#[test]
fn app_moves_to_a_checked_pipewire_monitor_reject_replacements_and_native_pulse() {
    use super::super::existing::tests::{null, pipewire};
    for case in ["normal", "native", "new_monitor"] {
        let fake = Fake::new();
        let mut input = if case == "native" { null() } else { pipewire() };
        input.index = 8;
        fake.sinks.borrow_mut()[2] = input.clone();
        let id = Id::read(&input).unwrap();
        let mut session = Routes::new(&id, &fake);
        let bus = live_bus();
        let rows = session.request(Request::Refresh, &bus);
        if case == "native" {
            assert!(rows.is_err());
            continue;
        }
        let key = rows.unwrap()[0].key;
        if case == "new_monitor" {
            fake.sinks.borrow_mut()[2].monitor_source_index = Some(999);
            assert!(session.request(Request::Set(key, true), &bus).is_err());
            assert!(fake.writes.borrow().is_empty());
            continue;
        }
        session.request(Request::Set(key, true), &bus).unwrap();
        assert!(session.restore());
        assert_eq!(*fake.writes.borrow(), [(21, 8), (21, 1)]);
    }
}

#[test]
fn boosted_streams_can_move_but_never_unmute_or_change_volume() {
    let fake = Fake::new();
    fake.live.borrow_mut()[0].gain =
        Gain::read(true, "mono", &serde_json::json!({"mono":{"value": 65537}}));
    let sink = Id::read(&surround()).unwrap();
    let bus = live_bus();
    let mut session = Routes::new(&sink, &fake);
    let row = session.request(Request::Refresh, &bus).unwrap().remove(0);
    assert_eq!(row.volume, None);
    assert!(row.muted);
    for edit in [Edit::Mute(false), Edit::Volume(50)] {
        assert!(
            session
                .request(Request::Adjust(row.key, edit), &bus)
                .is_err()
        );
    }
    let routed = session.request(Request::Set(row.key, true), &bus).unwrap();
    assert!(routed[0].muted && routed[0].routed);
    assert!(session.restore());
    assert_eq!(fake.edits.get(), 0);
    assert_eq!(*fake.writes.borrow(), [(21, 8), (21, 1)]);
}

#[test]
fn manual_controls_read_back_before_accepting_a_lost_ack_and_persist_after_stop() {
    let fake = Fake::new();
    let sink = Id::read(&surround()).unwrap();
    let bus = live_bus();
    let mut session = Routes::new(&sink, &fake);
    let key = session.request(Request::Refresh, &bus).unwrap()[0].key;
    assert_eq!(fake.edits.get(), 0);
    fake.lost.set(true);
    let first = session
        .request(Request::Adjust(key, Edit::Mute(true)), &bus)
        .unwrap();
    assert!(first[0].muted && !first[1].muted);
    assert_eq!(fake.edits.get(), 1);
    assert!(fake.writes.borrow().is_empty());
    let routed = session
        .request(Request::Set(first[0].key, true), &bus)
        .unwrap();
    assert_eq!(fake.edits.get(), 1);
    let next = session
        .request(Request::Adjust(routed[0].key, Edit::Volume(25)), &bus)
        .unwrap();
    assert!(next[0].routed && next[0].muted && next[0].volume == Some(25));
    assert!(!next[1].routed && !next[1].muted && next[1].volume == Some(50));
    assert!(session.restore());
    assert_eq!(fake.edits.get(), 2);
    assert!(fake.live.borrow()[0].gain.muted);
    assert_eq!(fake.live.borrow()[0].gain.percent(), Some(25));
    assert_eq!(*fake.writes.borrow(), [(21, 8), (21, 1)]);
}

#[test]
fn stale_mixer_state_is_rejected_even_when_the_displayed_percent_is_unchanged() {
    for case in ["muted", "balance", "new sink", "replaced app", "stopped"] {
        let fake = Fake::new();
        let sink = Id::read(&surround()).unwrap();
        let bus = live_bus();
        let mut session = Routes::new(&sink, &fake);
        let row = session.request(Request::Refresh, &bus).unwrap().remove(0);
        match case {
            "muted" => fake.live.borrow_mut()[0].gain.muted = true,
            "balance" => {
                fake.live.borrow_mut()[0].gain = Gain::read(
                    false,
                    "front-left,front-right",
                    &serde_json::json!({
                        "front-left":{"value":32768},"front-right":{"value":16383}
                    }),
                )
            }
            "new sink" => fake.live.borrow_mut()[0].sink = 2,
            "replaced app" => fake.live.borrow_mut()[0].id.pid += 1,
            _ => bus.stop(),
        }
        assert_eq!(fake.live.borrow()[0].gain.percent(), row.volume);
        for edit in [Edit::Volume(100), Edit::Mute(true)] {
            assert!(
                session
                    .request(Request::Adjust(row.key, edit), &bus)
                    .is_err(),
                "{case}"
            );
        }
        assert_eq!(fake.edits.get(), 0);
        assert!(fake.writes.borrow().is_empty());
    }
}

#[test]
fn individual_moves_survive_relinking_and_restore_each_original_without_matching_names() {
    let fake = Fake::new();
    let sink = Id::read(&surround()).unwrap();
    let bus = live_bus();
    let mut session = Routes::new(&sink, &fake);
    let rows = session.request(Request::Refresh, &bus).unwrap();
    // Two identical names, another stream already on our sink and a filter.
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].label, "player");
    assert_eq!(rows[1].label, "player (2)");
    assert!(fake.writes.borrow().is_empty());
    fake.lost.set(true);
    let next = session
        .request(Request::Set(rows[1].key, true), &bus)
        .unwrap();
    assert!(!next[0].routed && next[1].routed);
    assert!(
        session
            .request(Request::Set(rows[0].key, true), &bus)
            .is_err()
    );
    let both = session
        .request(Request::Set(next[0].key, true), &bus)
        .unwrap();
    assert!(both.iter().all(|r| r.routed));
    session
        .request(Request::Set(both[1].key, false), &bus)
        .unwrap();
    assert_eq!(*fake.writes.borrow(), [(22, 8), (21, 8), (22, 2)]);
    assert!(session.restore());
    assert_eq!(*fake.writes.borrow(), [(22, 8), (21, 8), (22, 2), (21, 1)]);
    assert!(session.restore());
    assert_eq!(fake.writes.borrow().len(), 4);
}

#[test]
fn reject_replaced_clients_outputs_and_stale_rows_before_arming_cleanup() {
    for case in [
        "stream",
        "client",
        "executable",
        "source",
        "default",
        "output",
        "virtual",
        "stopped",
    ] {
        let fake = Fake::new();
        let sink = Id::read(&surround()).unwrap();
        let bus = live_bus();
        let mut session = Routes::new(&sink, &fake);
        let key = session.request(Request::Refresh, &bus).unwrap()[0].key;
        match case {
            "stream" => fake.live.borrow_mut()[0].id.serial += 1 << 32,
            "client" => fake.live.borrow_mut()[0].id.client_serial += 1 << 32,
            "executable" => fake.live.borrow_mut()[0].id.binary = "other".into(),
            "source" => fake.live.borrow_mut()[0].sink = 2,
            "default" => fake.live.borrow_mut()[0].sink = 8,
            "output" => fake.sinks.borrow_mut()[0]
                .props
                .set_bytes(c"object.serial", b"111\0"),
            "virtual" => fake.sinks.borrow_mut()[2]
                .props
                .set_bytes(c"object.serial", b"112\0"),
            _ => bus.stop(),
        }
        assert!(
            session.request(Request::Set(key, true), &bus).is_err(),
            "{case}"
        );
        assert!(session.restore());
        assert!(fake.writes.borrow().is_empty(), "{case}");
    }
}

#[test]
fn a_missing_listing_during_refresh_or_stop_does_not_strand_a_player() {
    use super::super::existing::tests::pipewire;
    for refresh in [false, true] {
        let fake = Fake::new();
        let mut input = pipewire();
        input.index = 8;
        fake.sinks.borrow_mut()[2] = input.clone();
        let sink = Id::read(&input).unwrap();
        let mut session = Routes::new(&sink, &fake);
        let bus = live_bus();
        let key = session.request(Request::Refresh, &bus).unwrap()[0].key;
        let second = session.request(Request::Set(key, true), &bus).unwrap()[1].key;
        session.request(Request::Set(second, true), &bus).unwrap();
        fake.gap.set(true);
        if refresh {
            let rows = session.request(Request::Refresh, &bus).unwrap();
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|r| r.routed));
        }
        assert!(session.restore());
        assert_eq!(*fake.writes.borrow(), [(21, 8), (22, 8), (21, 1), (22, 2)]);
    }
}

#[test]
fn a_relisted_stream_must_still_have_the_same_owner_and_route() {
    for replacement in [false, true] {
        let fake = Fake::new();
        let sink = Id::read(&surround()).unwrap();
        let mut session = Routes::new(&sink, &fake);
        let bus = live_bus();
        let key = session.request(Request::Refresh, &bus).unwrap()[0].key;
        session.request(Request::Set(key, true), &bus).unwrap();
        fake.gap.set(true);
        if replacement {
            fake.live.borrow_mut()[0].id.client_serial += 1 << 32;
        } else {
            fake.live.borrow_mut()[0].sink = 2;
        }
        session.request(Request::Refresh, &bus).unwrap();
        fake.live.borrow_mut()[0] = app(21, 8);
        assert!(session.restore());
        assert_eq!(*fake.writes.borrow(), [(21, 8)]);
    }
}

#[test]
fn retrying_one_missing_stream_never_reclaims_an_observed_external_move() {
    let fake = Fake::new();
    let sink = Id::read(&surround()).unwrap();
    let mut session = Routes::new(&sink, &fake);
    let bus = live_bus();
    let first = session.request(Request::Refresh, &bus).unwrap()[0].key;
    let second = session.request(Request::Set(first, true), &bus).unwrap()[1].key;
    session.request(Request::Set(second, true), &bus).unwrap();

    // The first listing saw a change to 21 while 22 was relinking. Both
    // appear on our sink again by the time the second listing arrives.
    let until = Instant::now() + TIMEOUT;
    let mut list = fake.list(until).unwrap();
    list.entries[0].sink = 2;
    list.entries.remove(1);
    session.reconcile(list, until).unwrap();
    assert!(session.restore());
    assert_eq!(*fake.writes.borrow(), [(21, 8), (22, 8), (22, 2)]);
}

#[test]
fn release_external_moves_and_never_fall_back_to_an_unrelated_sink() {
    for case in [
        "external",
        "changed_back",
        "closed",
        "lost_output",
        "replaced",
    ] {
        let fake = Fake::new();
        let sink = Id::read(&surround()).unwrap();
        let bus = live_bus();
        let mut session = Routes::new(&sink, &fake);
        let key = session.request(Request::Refresh, &bus).unwrap()[0].key;
        let row = session.request(Request::Set(key, true), &bus).unwrap()[0].key;
        match case {
            "external" => fake.live.borrow_mut()[0].sink = 2,
            "changed_back" => {
                fake.live.borrow_mut()[0].sink = 2;
                assert!(session.request(Request::Set(row, false), &bus).is_err());
                fake.live.borrow_mut()[0].sink = 8;
            }
            "closed" => {
                fake.live.borrow_mut().remove(0);
            }
            "lost_output" => {
                fake.sinks.borrow_mut().remove(0);
            }
            _ => fake.live.borrow_mut()[0].id.pid += 1,
        }
        assert_eq!(session.restore(), case != "lost_output");
        assert_eq!(*fake.writes.borrow(), [(21, 8)], "{case}");
    }
}
