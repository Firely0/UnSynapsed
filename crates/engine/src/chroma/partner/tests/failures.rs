use super::*;

#[test]
fn reject_browser_metadata_unknown_capabilities_and_a_second_line() {
    with_server(|feed, _| {
        for line in [
            "GET / HTTP/1.1\r\nOrigin: https://example.invalid\r\n\r\n".into(),
            format!(
                "{}\n",
                HELLO.replace("\"restore\":true", "\"restore\":false")
            ),
            format!("{HELLO}\n{{}}\n"),
            format!("USL1 {}\n", ".".repeat(1024)),
            format!("{}\n", HELLO.replace("USL1", "USL2")),
        ] {
            let session = Session::simulated(feed).unwrap();
            let mut client = Client::connect(&session);
            client.write(&line);
            let status = stage(&session, Stage::Ended(End::Rejected));
            assert!(status.offer.is_none() && !status.restored);
        }
    });
}

#[test]
fn wrong_code_revokes_the_socket_and_good_code_cannot_revive_it() {
    with_server(|feed, discovery| {
        link(game(discovery, "Test"), 0xabcdef);
        let session = Session::simulated(feed).unwrap();
        let (mut client, original) = Client::pair(&session);
        assert!(!session.verify(if original == "00000000" {
            "11111111"
        } else {
            "00000000"
        }));
        assert!(!session.verify(&original));
        assert!(!session.approve(&MAPPING));
        client.end();
        assert!(!stage(&session, Stage::Ended(End::Code)).restored);
    });
}

#[test]
fn a_stale_or_trailing_frame_receipt_is_never_a_new_grant() {
    with_server(|feed, discovery| {
        link(game(discovery, "Test"), 255);
        for (reply, end) in [
            ("stale", End::Unconfirmed),
            ("trailing", End::Unconfirmed),
            ("idle", End::Unconfirmed),
            ("unknown", End::Unconfirmed),
            ("conflict", End::Conflict),
        ] {
            let session = Session::simulated(feed).unwrap();
            let mut client = Client::enroll(&session);
            client.next("frame");
            match reply {
                "stale" => client.write("{\"seq\":1,\"ack\":\"applied\"}\n"),
                "trailing" => client.write(&format!(
                    "{}\nextra",
                    json!({"seq":client.seq, "ack":"applied"})
                )),
                _ => client.reply(reply),
            }
            assert!(!stage(&session, Stage::Ended(end)).restored);
        }
    });
}

#[test]
fn do_not_confirm_partial_disconnected_late_or_conflicting_restores() {
    with_server(|feed, discovery| {
        link(game(discovery, "Simulator"), 0x0f00);
        for (case, end) in [
            ("partial", End::Unconfirmed),
            ("disconnect", End::Unconfirmed),
            ("trailing", End::Unconfirmed),
            ("timeout", End::Unconfirmed),
            ("malformed", End::Unconfirmed),
            ("unknown", End::Unconfirmed),
            ("conflict", End::Conflict),
        ] {
            let session = Session::simulated(feed).unwrap();
            let mut client = Client::enroll(&session);
            client.next("frame");
            client.reply("applied");
            stage(&session, Stage::Active);
            session.stop();
            client.next("restore");
            assert!(Session::simulated(feed).is_none());
            match case {
                "disconnect" => drop(client),
                "partial" => {
                    client.write("{\"seq\":");
                    drop(client);
                }
                "trailing" => client.write(&format!(
                    "{}\n{{}}\n",
                    json!({"seq":client.seq, "ack":"restored"})
                )),
                "malformed" => client.write("no\n"),
                "timeout" => {}
                _ => client.reply(case),
            }
            assert!(!stage(&session, Stage::Ended(end)).restored);
        }
    });
}

#[test]
fn an_editor_drop_cannot_replace_the_owner_during_recovery() {
    with_server(|feed, discovery| {
        link(game(discovery, "Simulator"), 1);
        let session = Session::simulated(feed).unwrap();
        let mut client = Client::enroll(&session);
        client.next("frame");
        client.reply("applied");
        drop(session);
        client.next("restore");
        assert!(Session::simulated(feed).is_none());
        client.reply("restored");
        client.end();
    });
}

#[test]
fn hidden_locked_stale_restarted_and_expired_owners_release_before_another_frame() {
    with_server(|feed, discovery| {
        let sender = game(discovery, "Simulator");
        link(sender, 1);
        for (cause, end) in [
            ("hidden", End::Stopped),
            ("desktop", End::Desktop),
            ("stale", End::Expired),
            ("expired", End::Expired),
            ("restarted", End::Stopped),
        ] {
            let live = Arc::new(AtomicBool::new(true));
            let guard = live.clone();
            let session =
                Session::open(feed, move || Some(move || guard.load(Ordering::SeqCst))).unwrap();
            let mut client = Client::enroll(&session);
            client.next("frame");
            match cause {
                "hidden" => {
                    session.update(false);
                }
                "desktop" => live.store(false, Ordering::SeqCst),
                "stale" => session.shared.lock().unwrap().heartbeat -= WINDOW,
                "expired" => session.shared.lock().unwrap().expires = Instant::now(),
                "restarted" => feed.state().generation += 1,
                _ => unreachable!(),
            }
            client.reply("applied");
            link(sender, 2);
            session.update(true);
            client.next("restore");
            client.reply("restored");
            client.end();
            let status = stage(&session, Stage::Ended(end));
            assert!(status.restored);
        }
    });
}
