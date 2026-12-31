"""Opt-in Chroma Link receiver for UnSynapsed. Python 3.10+, standard library.

See docs/game-lighting.md. Only run from a trusted local integration. Callbacks
must be bounded, including any I/O. A real bridge needs its own ownership,
readback and fail-safe restore logic. This module knows no device protocol.
"""
from __future__ import annotations

import json
import re
import socket
import time
from typing import Protocol


class Conflict(Exception):
    """Ownership or identity changed. Leave the external state alone."""


class Unknown(Exception):
    """The receiver cannot confirm a change. Check the lights manually."""


class Receiver(Protocol):
    def pair(self, code: str) -> None:
        """Display transiently to the user in the companion."""
        ...

    def approve(self, channels: tuple[int, ...]) -> bool:
        """Return True only on explicit confirmation of this exact mapping."""
        ...

    def frame(self, rgb: tuple[tuple[int, int, int] | None, ...]) -> None:
        """Check identity and ownership, acquire if idle and verify the frame."""
        ...

    def verify(self) -> None:
        """Check that the same outputs are still under exclusive control."""
        ...

    def restore(self) -> None:
        """Restore, verify and release only outputs you still own."""
        ...


def _check(condition):
    if not condition:
        raise ValueError("Invalid lighting exchange")


def _number(n, low, high):
    return type(n) is int and low <= n <= high


def _label(text):
    return (isinstance(text, str) and text == text.strip()
            and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9 _-]{0,31}", text))


def _object(pairs):
    value = dict(pairs)
    _check(len(value) == len(pairs))
    return value


def _receive(wire, deadline):
    data = bytearray()
    while b"\n" not in data:
        left = deadline - time.perf_counter()
        if left <= 0:
            raise TimeoutError
        wire.settimeout(left)
        block = wire.recv(1024 - len(data))
        if not block:
            raise ConnectionError
        data.extend(block)
        _check(len(data) < 1024 or data.endswith(b"\n"))
    # The host must wait for a reply before sending another message.
    _check(data.count(b"\n") == 1 and data.endswith(b"\n"))
    value = json.loads(data.decode("ascii"), object_pairs_hook=_object)
    _check(type(value) is dict)
    return value


def _send(wire, value, prefix=b""):
    wire.settimeout(0.5)
    wire.sendall(prefix + json.dumps(value, separators=(",", ":")).encode("ascii") + b"\n")


class _Run:
    def __init__(self, count, rate, receiver):
        self.count = count
        self.rate = rate
        self.receiver = receiver
        self.channels = None
        self.ready = False
        self.owned = False
        self.last = None

    def release(self):
        if self.owned:
            # Do not retry if restoration itself loses the receipt.
            self.owned = False
            self.receiver.restore()

    def respond(self, seq, fields, now):
        _check(_number(fields.get("seq"), seq, seq))
        op = fields.get("op")
        extra = fields.keys() - {"op", "seq"}
        if seq == 1:
            _check(op == "pair" and extra == {"code", "channels", "lease_ms"})
            _check(_number(fields["channels"], 5, 5) and _number(fields["lease_ms"], 2000, 2000))
            code = fields["code"]
            _check(isinstance(code, str) and re.fullmatch("[0-9]{8}", code))
            self.receiver.pair(code)
            return "waiting"
        if op == "end":
            _check(not extra and not self.owned)
            return "ended"
        if not self.ready:
            if op == "wait":
                _check(not extra and self.channels is None)
                return "waiting"
            _check(op == "review" and extra == {"rate", "channels"})
            _check(_number(fields["rate"], self.rate, self.rate))
            mapping = fields["channels"]
            _check(isinstance(mapping, list) and len(mapping) == self.count)
            _check(all(_number(n, 0, 5) for n in mapping) and any(mapping))
            _check(self.channels is None or self.channels == tuple(mapping))
            self.channels = tuple(mapping)
            self.ready = self.receiver.approve(self.channels) is True
            return "ready" if self.ready else "waiting"
        if op == "frame":
            _check(extra == {"rgb"} and isinstance(fields["rgb"], list))
            colors = fields["rgb"]
            _check(len(colors) == self.count)
            mapped = {}
            for channel, color in zip(self.channels, colors):
                if channel:
                    _check(isinstance(color, list) and len(color) == 3)
                    _check(all(_number(n, 0, 255) for n in color))
                    _check(mapped.setdefault(channel, color) == color)
                else:
                    _check(color is None)
            _check(self.last is None or now - self.last >= 1 / self.rate)
            self.last = now
            self.receiver.frame(tuple(None if c is None else tuple(c) for c in colors))
            self.owned = True
            return "applied"
        if op == "hold":
            _check(not extra and self.owned)
            self.receiver.verify()
            return "owned"
        if op == "restore":
            _check(not extra and self.owned)
            self.release()
            return "restored"
        _check(op == "idle" and not extra and not self.owned)
        return "idle"


def run(port: int, name: str, zones: tuple[str, ...], rate: int, receiver: Receiver):
    """Connect once to the user-selected local port. No reconnect or replay.

    Confirm in both apps before returning True from approve(). Each callback
    must return within the host's one-second reply deadline. Raise Conflict
    or Unknown on failure, having already handled any safe local recovery.
    """
    _check(_number(port, 1, 65535) and _number(rate, 1, 30))
    _check(_label(name) and isinstance(zones, tuple) and 1 <= len(zones) <= 5)
    _check(all(_label(z) for z in zones) and len(zones) == len({z.lower() for z in zones}))
    state = _Run(len(zones), rate, receiver)
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as wire:
        wire.settimeout(2)
        wire.connect(("127.0.0.1", port))
        _send(wire, dict(bridge=name, zones=zones, rate=rate, exclusive=True, restore=True), b"USL1 ")
        seq = 0
        # On Windows before Python 3.13, monotonic() can round a valid
        # 100 ms frame interval down to 93 ms. Use the same high-resolution
        # clock for frame spacing, partial reads and reply deadlines.
        now = time.perf_counter()
        try:
            while True:
                fields = _receive(wire, now + 2)
                current = time.perf_counter()
                if current - now >= 2:
                    raise TimeoutError
                now = current
                seq += 1
                try:
                    ack = state.respond(seq, fields, now)
                except (Conflict, Unknown) as error:
                    state.owned = False
                    _send(wire, dict(seq=seq, ack="conflict" if isinstance(error, Conflict) else "unknown"))
                    raise
                if time.perf_counter() - now >= 1:
                    raise TimeoutError
                _send(wire, dict(seq=seq, ack=ack))
                if ack == "ended":
                    return
        finally:
            state.release()
