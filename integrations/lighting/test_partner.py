"""No desktop, hardware, key entry or real listener needed."""
import json
import os
import sys
import unittest
from unittest.mock import patch

from demo import Lamps, ZONES
import partner


def message(seq, op, **data):
    return dict(seq=seq, op=op, **data)


PAIR = message(1, "pair", code="01234567", channels=5, lease_ms=2000)
REVIEW = message(2, "review", channels=[4, 1, 0, 3, 1], rate=10)
RGB = [[1, 2, 3], [15, 16, 255], None, [198, 124, 33], [15, 16, 255]]
FRAME = message(3, "frame", rgb=RGB)


class Simulated(Lamps):
    def __init__(self):
        super().__init__()
        self.restores = 0

    def pair(self, code):
        self.code = code

    def approve(self, channels):
        self.mapping = channels
        return True

    def restore(self):
        self.restores += 1
        super().restore()


class Wire:
    """Single-message fake socket, with independent input and output."""

    def __init__(self, events):
        self.incoming = [(e if type(e) is bytes else json.dumps(e).encode() + b"\n")
                         for e in events]
        self.replies = []

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.closed = True

    def connect(self, endpoint):
        self.endpoint = endpoint

    def settimeout(self, _):
        pass

    def recv(self, _):
        return self.incoming.pop(0) if self.incoming else b""

    def sendall(self, data):
        self.replies.append(data)


class Client(unittest.TestCase):
    def setUp(self):
        self.receiver = Simulated()
        self.initial = self.receiver.colors.copy()

    def run_script(self, *events):
        self.wire = Wire(events)
        with patch.object(partner.socket, "socket", return_value=self.wire):
            partner.run(50000, "Test 1", ZONES, 10, self.receiver)

    def test_pair_review_hold_and_restore_exactly_once(self):
        events = [PAIR, REVIEW, FRAME, message(4, "hold"), message(5, "restore"),
                  message(6, "idle"), message(7, "end")]
        self.run_script(*events)
        self.assertEqual(self.wire.endpoint, ("127.0.0.1", 50000))
        self.assertTrue(self.wire.closed)
        self.assertEqual(self.receiver.code, "01234567")
        self.assertEqual(self.receiver.mapping, (4, 1, 0, 3, 1))
        self.assertEqual(self.receiver.colors, self.initial)
        self.assertEqual(self.receiver.restores, 1)
        self.assertTrue(self.wire.replies[0].startswith(b"USL1 "))
        expected = ["waiting", "ready", "applied", "owned", "restored", "idle", "ended"]
        self.assertEqual([json.loads(row) for row in self.wire.replies[1:]],
                         [dict(seq=i, ack=a) for i, a in enumerate(expected, 1)])

    def test_reject_pending_stale_reassigned_or_malformed_data(self):
        for events in [
            (dict(PAIR, lease_ms=2001),),
            (dict(PAIR, code="not real"),),
            (dict(PAIR, unknown=True),),
            (PAIR, dict(FRAME, seq=2)),
            (PAIR, dict(REVIEW, channels=[0] * 5)),
            (PAIR, dict(REVIEW, rate=9)),
            (PAIR, REVIEW, dict(FRAME, seq=True)),
            (PAIR, REVIEW, dict(FRAME, seq=2)),
            (PAIR, REVIEW, dict(FRAME, rgb=RGB[:2] + [[0, 0, 0]] + RGB[3:])),
            (PAIR, REVIEW, dict(FRAME, rgb=[[0, 0, 256]] + RGB[1:])),
            (PAIR, REVIEW, dict(FRAME, rgb=[[True, 0, 1]] + RGB[1:])),
            (PAIR, REVIEW, dict(FRAME, rgb=RGB[:-1] + [[0, 0, 0]])),
            (PAIR, REVIEW, message(3, "hold")),
            (PAIR, REVIEW, message(3, "restore")),
            (PAIR, REVIEW, b'{"seq":3,"op":"idle","op":"idle"}\n'),
            (PAIR, REVIEW, b'{"seq":3,"op":"idle"}\ntrailing'),
            (PAIR, REVIEW, b"." * 1024),
        ]:
            with self.subTest(events=events), self.assertRaises(ValueError):
                self.run_script(*events)
            self.assertTrue(self.wire.closed)
            self.assertEqual(self.receiver.colors, self.initial)
            self.assertEqual(self.receiver.restores, 0)
        self.receiver.approve = lambda channels: False
        with self.assertRaises(ValueError):
            self.run_script(PAIR, REVIEW, dict(REVIEW, seq=3, channels=[5] * 5))

    def test_disconnect_malformed_hold_and_expired_lease_restore_owned_lamps(self):
        with self.assertRaises(ConnectionError):
            self.run_script(PAIR, REVIEW, FRAME)
        with self.assertRaises(ValueError):
            self.run_script(PAIR, REVIEW, FRAME, message(4, "idle"))
        self.assertEqual(self.receiver.restores, 2)
        self.assertEqual(self.receiver.colors, self.initial)
        # Initial time and three completed input/ack cycles. A partial line
        # must keep its original deadline.
        times = [0.0] * 10 + [1.8, 2.1]
        with patch.object(partner.time, "perf_counter", side_effect=times):
            with self.assertRaises(TimeoutError):
                self.run_script(PAIR, REVIEW, FRAME, b"{")
        self.assertEqual(self.receiver.restores, 3)
        self.assertEqual(self.receiver.colors, self.initial)

    def test_resume_respects_the_frame_interval_on_coarse_windows_clocks(self):
        # A 101 ms gap can span only six 15.625 ms Windows clock ticks.
        events = [PAIR, REVIEW, FRAME, message(4, "restore"), dict(FRAME, seq=5),
                  message(6, "restore"), message(7, "end")]
        with patch.object(partner, "time") as clock:
            clock.monotonic.side_effect = lambda: 0.094 if self.receiver.restores else 0.0
            clock.perf_counter.side_effect = lambda: 0.101 if self.receiver.restores else 0.0
            self.run_script(*events)
        self.assertEqual(self.receiver.restores, 2)
        self.assertEqual(self.receiver.colors, self.initial)

    def test_early_frame_after_resume_is_still_rejected(self):
        with patch.object(partner, "time") as clock:
            clock.monotonic.side_effect = lambda: 0.109 if self.receiver.restores else 0.0
            clock.perf_counter.side_effect = lambda: 0.099 if self.receiver.restores else 0.0
            with self.assertRaises(ValueError):
                self.run_script(PAIR, REVIEW, FRAME, message(4, "restore"), dict(FRAME, seq=5))
        self.assertEqual(self.receiver.restores, 1)
        self.assertEqual(self.receiver.colors, self.initial)

    def test_unselected_zones_are_never_claimed(self):
        state = partner._Run(5, 10, self.receiver)
        for event in [PAIR, REVIEW, FRAME]:
            state.respond(event["seq"], event, 0)
        self.assertEqual(self.receiver.colors[0], (1, 2, 3))
        self.assertEqual(self.receiver.colors[2], self.initial[2])
        self.receiver.colors[2] = (255, 255, 255)
        state.respond(4, message(4, "hold"), 0.01)
        with self.assertRaises(ValueError):
            state.respond(5, dict(FRAME, seq=5), 0.09)
        state.release()
        self.initial[2] = (255, 255, 255)
        self.assertEqual(self.receiver.colors, self.initial)

    def test_ownership_loss_and_ambiguous_restore_are_never_retried(self):
        original = self.receiver.verify

        def lose_ownership():
            self.receiver.colors[0] = (4, 4, 4)
            original()

        self.receiver.verify = lose_ownership
        with self.assertRaises(partner.Conflict):
            self.run_script(PAIR, REVIEW, FRAME, message(4, "hold"))
        self.assertEqual(self.receiver.colors[0], (4, 4, 4))
        self.assertEqual(json.loads(self.wire.replies[-1])["ack"], "conflict")
        self.assertEqual(self.receiver.restores, 0)
        self.receiver = Simulated()
        with patch.object(self.receiver, "restore", side_effect=partner.Unknown) as restore:
            with self.assertRaises(partner.Unknown):
                self.run_script(PAIR, REVIEW, FRAME, message(4, "restore"))
            restore.assert_called_once()
            self.assertEqual(json.loads(self.wire.replies[-1])["ack"], "unknown")

    def test_invalid_labels_or_ports_do_not_connect(self):
        with patch.object(partner.socket, "socket") as open_socket:
            for name, zones in [("Local", ("Left", "left")), ("Local", ("Right\n",)),
                                ("", ZONES), ("Demo/API", ZONES), ("Local", ())]:
                with self.assertRaises(ValueError):
                    partner.run(50000, name, zones, 10, self.receiver)
            for port in [0, 65536, False, "127.0.0.1"]:
                with self.assertRaises(ValueError):
                    partner.run(port, "Test 1", ZONES, 10, self.receiver)
            open_socket.assert_not_called()


def isolated_fixture():
    """Called by the ignored Rust integration test with its private listener."""
    class Fixture(Simulated):
        frames = 0

        def approve(self, channels):
            return channels == (5, 1, 0, 4, 1)

        def frame(self, rgb):
            first = ((13, 14, 15), (1, 2, 3), None, (0, 0, 0), (1, 2, 3))
            red = (9, 0, 0)
            second = (red, red, None, red, red)
            if rgb != (first, second)[self.frames]:
                raise AssertionError("Unexpected fixture output")
            super().frame(rgb)
            self.frames += 1

    lamps = Fixture()
    initial = lamps.colors.copy()
    port = int(os.environ["UNSYNAPSED_TEST_PARTNER_PORT"])
    partner.run(port, "Fixture", ZONES, 10, lamps)
    if lamps.restores != 2 or lamps.frames != 2 or lamps.colors != initial:
        raise AssertionError("Incomplete fixture")


if __name__ == "__main__":
    if sys.argv[1:] == ["--isolated-fixture"]:
        isolated_fixture()
    else:
        unittest.main()
