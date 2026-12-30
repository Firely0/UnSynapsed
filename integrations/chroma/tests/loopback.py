"""Exercise the native ABI against two private HTTP listeners. No app or hardware."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import threading
import time

CLIENT, PRODUCTION = sys.argv[1:]
ROOT = "/razer/chromasdk"
PREFIX = "/chromasdk"
DESKTOP = "devid=EB96AB11-E327-4BC0-B3E3-862BBB963B5D"
MODEL = "devid=F85E7473-8F03-45B6-A16E-CE26CB8D2441"
CHROMABOX = "devid=BB2E9C9B-B0D2-461A-BA52-230B5D6C3609"
EFFECT_ID = MODEL.split("=")[1]
CLASSES = ["keyboard", "mouse", "headset", "mousepad", "keypad", "chromalink"]

# Synthetic models exercise all output types and the unsigned count range.
QUERIES = {
    f"{PREFIX}/devid={i:08X}-0000-0000-0000-000000000000": {"result": 0, **fields}
    for i, fields in enumerate([
        *({"type": kind, "connected": kind - 1} for kind in range(1, 8)),
        {"type": 8, "connected": 0xffffffff},
        {"type": 0, "connected": 1},
        {"type": 9, "connected": 1},
        {"type": "2", "connected": 1},
        {"type": 1, "connected": True},
        {"type": 1, "connected": 0x100000000},
        {"type": 1},
        {"connected": 1},
        {"result": 4319},
    ], 1)
}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    disable_nagle_algorithm = True

    def log_message(self, *args):
        pass

    def handle_request(self):
        state = self.server.state
        size = int(self.headers.get("Content-Length", 0))
        body = json.loads(self.rfile.read(size)) if size else None
        if (self.headers.get("Host") != f"127.0.0.1:{self.server.server_port}"
                or "Cookie" in self.headers or "Authorization" in self.headers):
            state.bad_headers = True
        state.calls.append((self.command, self.path, body))
        if state.scenario == "stall":
            self.close_connection = True
            self.connection.settimeout(5)
            self.rfile.read(1)  # Wait for the client to enforce its own timeout.
            return
        payload = state.dispatch(self.server.server_port, self.command, self.path, body)
        data = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
        if state.scenario == "redirect":
            self.send_response(302)
            self.send_header("Location", f"http://127.0.0.1:{state.port}/redirected")
        else:
            self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Set-Cookie", "unwanted=1; Path=/")
        self.send_header("Content-Length", str(len(data)))
        if (state.scenario in {"oversize", "redirect"} or len(state.calls) % 1024 == 0
                or (self.command == "DELETE" and self.path == PREFIX)):
            self.send_header("Connection", "close")
        self.end_headers()
        try:
            self.wfile.write(data)
        except ConnectionError:
            pass

    do_GET = do_PUT = do_POST = do_DELETE = handle_request


@contextmanager
def serve():
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        if server.server_port == 54235:
            # Avoid the production port even if a machine's dynamic range includes it.
            with serve() as replacement:
                yield replacement
                return
        thread = threading.Thread(target=server.serve_forever, args=(0.02,))
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


class Scenario:
    def __init__(self, scenario, port):
        self.scenario = scenario
        self.port = port
        self.calls = []
        self.beats = []
        self.link_frames = []
        self.queries = 0
        self.saved = False
        self.bad_headers = False

    def selector_status(self):
        self.queries += 1
        fields = ("keyboard", "mouse", "headset", "mousepad", "keypad", "system", "speaker", "link")
        mask = sum(1 << CLASSES.index(device) for device in self.classes)
        counts = {
            63: (2, 1, 1, 1, 1, 2, 2, 1),
            5: (2, 0, 1, 0, 0, 1, 1, 0),
            32: (0, 0, 0, 0, 0, 1, 1, 1),
            2: (0, 1, 0, 0, 0, 0, 0, 0),
            1: (0, 0, 0, 0, 0, 1, 0, 0),
        }[mask]
        status = {"result": 0, "active": True, "connected": True, "connected_mask": mask,
                  **{f"count_{field}": count for field, count in zip(fields, counts)}}
        if self.scenario == "--bad-selectors":
            if self.queries == 1:
                del status["count_link"]
            elif self.queries == 2:
                status["count_mouse"] = True
            elif self.queries == 3:
                status["count_system"] = 0x100000000
            elif self.queries == 4:
                status.update(count_keyboard=1, count_system=0xffffffff)
            elif self.queries == 5:
                status["count_speaker"] = 1
            elif self.queries == 6:
                status["count_system"] = 0
            elif self.queries == 7:
                status.update(connected_mask=33, count_link=1)
            elif self.queries == 8:
                status["count_system"] = 0xffffffff
            elif self.queries == 9:
                status.update(connected_mask=0, connected=False, count_system=0)
        return status

    def dispatch(self, port, method, path, data):
        if port != self.port:
            if method == "GET":
                if self.scenario == "oversize":
                    return b" " * 4097
                if self.scenario == "malformed":
                    return b"{bad json"
                if self.scenario == "duplicate":
                    return b'{"provider":"Other","provider":"UnSynapsed"}'
                if self.scenario == "foreign":
                    return {"provider": "Other"}
                return {"provider": "UnSynapsed", "version": "4.0.0"}
            if self.scenario == "full":
                return {"result": 8}
            if self.scenario in ("--selectors", "--bad-selectors"):
                self.classes = data["device_supported"]
            uri = f"http://127.0.0.1:{self.port}{PREFIX}"
            if self.scenario == "wrong-port":
                uri = f"http://127.0.0.1:{port}{PREFIX}"
            if self.scenario == "wrong-host":
                uri = f"http://localhost:{self.port}{PREFIX}"
            if self.scenario == "wrong-path":
                uri += "?next=elsewhere"
            response = {"sessionid": self.port, "uri": uri}
            if self.scenario == "--reactive":
                response["unsynapsed_reactive"] = 1
            if self.scenario == "--plugin":
                assert data["unsynapsed_haptics"] == 1
                response["unsynapsed_haptics"] = 1
            return response

        if path == PREFIX + "/heartbeat":
            self.beats.append(time.monotonic())
            if self.scenario == "--notifications" and self.queries >= 8:
                return {"result": 1168}
            if self.scenario == "bad-tick":
                return {"tick": 0}
            if self.scenario == "--heartbeat-failure" and len(self.beats) > 1:
                return {"result": 1168}
            return {"tick": len(self.beats)}
        if path == PREFIX + "/editor":
            return next(self.editor_replies, {"result": 87})
        if path == PREFIX + "/status":
            if self.scenario in ("--selectors", "--bad-selectors"):
                return self.selector_status()
            if self.scenario == "--idle-cycle":
                return {"result": 0, "active": len(self.link_frames) >= 3}
            if self.scenario == "--notifications":
                self.queries += 1
                enabled = self.queries != 6
                status = {"result": 0, "active": enabled, "connected": enabled,
                          "connected_mask": 1 if enabled else 0}
                if self.queries != 1:
                    status.update(enabled=enabled, access=enabled)
                if self.queries == 2:
                    status["active"] = False
                return status
            if self.scenario == "--bad-status":
                return {"result": 0, "active": False, "connected": False, "connected_mask": 33}
            return {"result": 0, "active": False, "connected": True, "connected_mask": 33}
        if method == "GET" and path.startswith(PREFIX + "/devid="):
            if path == PREFIX + "/" + DESKTOP:
                return {"result": 50}
            if path == PREFIX + "/" + CHROMABOX:
                return {"result": 0, "type": 8, "connected": 1}
            if path == PREFIX + "/" + MODEL:
                return {"result": 0, "type": 1, "connected": 2}
            if self.scenario == "--query" and path in QUERIES:
                return QUERIES[path]
            return {"result": 87}
        if self.scenario == "--playback-error" and path == PREFIX + "/headset" and method == "PUT":
            return {"result": 4319}
        if path == PREFIX + "/chromalink" and method == "PUT":
            self.link_frames.append(time.monotonic())
            if self.scenario == "--animation-error" and len(self.link_frames) >= 2:
                return {"result": 4319}
        if path == PREFIX + "/event":
            if data["name"] in ("@Heal_Haptic", "Unmapped_Lighting_Event", 'Test "雪" 🎨'):
                return {"result": 1168}
            if data["name"] == "@Idle_Red;hotkeys=" or "\\" in data["name"]:
                return {"result": 87}
        if self.scenario == "--mixed" and method == "PUT":
            if path == PREFIX + "/" + MODEL:
                return {
                    1: {"result": 4319},
                    2: {"result": 0, "published_mask": 2},  # Outside registration.
                    3: {"result": 0, "published_mask": 33},  # Not a single model.
                    4: {"result": 0, "published_mask": True},
                }.get(data["param"]["color"], {"result": 0, "published_mask": 1})
            if path == PREFIX + "/" + DESKTOP:
                return {"result": 0, "published_mask": 33}
        if path == PREFIX + "/effect":
            if not self.saved or data != {"id": EFFECT_ID}:
                return {"result": 1168}
            if method == "DELETE":
                self.saved = False
            elif self.scenario == "--mixed":
                return {"result": 0, "published_mask": self.saved_mask}
        elif self.scenario == "--lost":
            return {"result": "0"}
        elif method == "POST" and path != PREFIX + "/event":
            self.saved = True
            self.saved_mask = 33 if path == PREFIX + "/" + DESKTOP else 1
            return {"result": 0, "id": "z" * 36 if self.scenario == "--bad-id" else EFFECT_ID}
        return {"result": 0}


def exercise(root, instance, scenario, error=None, cwd=None, extra=(), editor_script=()):
    case = Scenario(scenario, instance.server_port)
    case.editor_replies = (reply for _, _, reply in editor_script)
    root.state = instance.state = case
    print(f"Running {scenario}", flush=True)
    args = [scenario] if error is None else ["--init-error", str(error)]
    dialog = scenario == "--editor-dialog"
    result = subprocess.run([str(Path(CLIENT).resolve()), str(root.server_port), *args, *extra],
                            timeout=25, check=True, cwd=cwd, input=b"GC" if dialog else None,
                            stdout=subprocess.PIPE if dialog else None)
    if dialog:
        assert result.stdout.splitlines() == [b"READY", b"OPEN"]
    if editor_script:
        admin = {("GET", ROOT), ("POST", ROOT), ("DELETE", PREFIX), ("PUT", PREFIX + "/heartbeat")}
        assert [call for call in case.calls if call[:2] not in admin] == [
            (verb, PREFIX + "/editor", body) for verb, body, _ in editor_script
        ]
    assert not case.bad_headers
    assert case.calls[0] == ("GET", ROOT, None)
    if error is not None:
        size = 1
        if scenario.startswith("wrong-") or scenario == "full":
            size = 2
        if scenario == "bad-tick":
            size = 3
        assert len(case.calls) == size, case.calls
        return case

    assert case.calls[1][0:2] == ("POST", ROOT)
    assert case.calls[1][2]["unsynapsed_editor"] == 1
    for method, path, info in case.calls:
        if method == "POST" and path == ROOT:
            if {"keyboard", "keypad", "mouse"}.intersection(info["device_supported"]):
                assert info["unsynapsed_reactive"] == 1
            else:
                assert "unsynapsed_reactive" not in info
    assert case.beats
    if scenario == "--lost":
        assert len(case.calls) == 4
    elif scenario == "--heartbeat-failure":
        assert len(case.beats) == 2 and len(case.calls) == 4
    elif scenario == "--notifications":
        assert case.queries == 8 and case.calls.count(("DELETE", PREFIX, None)) == 1
    else:
        assert case.calls[-1] == ("DELETE", PREFIX, None)
    return case


def direct_frames(case):
    return [(path.removeprefix(PREFIX + "/"), data) for method, path, data in case.calls
            if method == "PUT" and path not in {PREFIX + "/heartbeat", PREFIX + "/effect"}]


def frames(case):
    assert case.calls[1][2] == {
        "title": 'Tests "雪" \\ 🎨', "category": "application", "device_supported": CLASSES,
        "unsynapsed_editor": 1, "unsynapsed_routing": 1, "unsynapsed_reactive": 1,
    }
    assert ("POST", PREFIX + "/event", {"name": 'Test "雪" 🎨'}) in case.calls
    assert ("POST", PREFIX + "/keyboard", {"effect": "CHROMA_STATIC", "param": {"color": 0x12345}}) in case.calls
    draws = direct_frames(case)
    assert len(draws) == 16
    assert draws[0] == ("mouse", {"effect": "CHROMA_STATIC", "param": {"color": 0x12345}})
    assert draws[1][0] == "keyboard" and draws[1][1]["effect"] == "CHROMA_CUSTOM2"
    keys = draws[1][1]["param"]
    assert len(keys["color"]) == 8 and keys["color"][7][23] == 11
    assert len(keys["key"]) == 6 and keys["key"][5][21] == 0xff000011
    assert draws[2][0] == DESKTOP and draws[2][1]["param"][18][36] == 13
    assert draws[3] == (MODEL, draws[0][1])
    assert draws[4][0] == MODEL and draws[4][1]["param"][29][29] == 14
    dimensions = [
        ("keyboard", 6, 22, False), ("mouse", 1, 30, False), ("mouse", 9, 7, True),
        ("headset", 1, 5, False), ("mousepad", 1, 15, False), ("mousepad", 1, 20, True),
        ("keypad", 4, 5, False), ("chromalink", 1, 5, False),
    ]
    for (path, draw), (name, rows, cols, extended) in zip(draws[5:13], dimensions):
        pixels = [list(range(r * cols, (r + 1) * cols)) for r in range(rows)]
        assert path == name
        assert draw == {"effect": "CHROMA_CUSTOM2" if extended else "CHROMA_CUSTOM",
                        "param": pixels[0] if rows == 1 else pixels}
    assert draws[13] == ("chromalink", {"effect": "CHROMA_NONE"})
    assert draws[14][0] == MODEL and draws[14][1]["param"][29][29] == 41
    assert draws[15] == (MODEL, {"effect": "CHROMA_STATIC", "param": {"color": 41}})


def layers(root, instance):
    scratch = Path(CLIENT).resolve().parent if os.name == "nt" else None
    with tempfile.TemporaryDirectory(prefix="layers-", dir=scratch) as temp:
        # A valid file must stay closed when an edit references its name.
        path = Path(temp) / "closed.chroma"
        clip = struct.pack("<IBBIf5I", 1, 0, 0, 1, 60, 7, 7, 7, 7, 7)
        path.write_bytes(clip)
        case = exercise(root, instance, "--layers", cwd=temp)
        assert path.read_bytes() == clip

    expected = [("PUT", PREFIX + "/chromalink", {"effect": "CHROMA_CUSTOM", "param": [n] * 5})
                for n in [4, 6, 0]]
    for border, effect in [(0, "CHROMA_CUSTOM_KEY"), (1, "CHROMA_CUSTOM2")]:
        colors = [[37] * (22 + 2 * border) for _ in range(6 + 2 * border)]
        colors[2 + border][3 + border] = 41
        keys = [[0] * 22 for _ in range(6)]
        keys[2][3] = 0x01000000 | 50
        keys[3][2] = 0x01000000
        keys[5][21] = 0x01000000 | 52
        expected.append(("PUT", PREFIX + "/keyboard",
                         {"effect": effect, "param": {"color": colors, "key": keys}}))
    admin = {("GET", ROOT), ("POST", ROOT), ("DELETE", PREFIX), ("PUT", PREFIX + "/heartbeat")}
    assert [call for call in case.calls if call[:2] not in admin] == expected


def plugin(case):
    assert case.calls[1][2] == {
        "title": "Plugin runtime", "category": "game", "device_supported": CLASSES,
        "unsynapsed_editor": 1, "unsynapsed_routing": 1, "unsynapsed_haptics": 1, "unsynapsed_reactive": 1,
    }
    assert [body for method, path, body in case.calls if method == "POST" and path == PREFIX + "/event"] == [
        {"name": "@Idle_Green;hotkeys=W,A,S,D"},
        {"name": "@Idle_Red;hotkeys=Q;hotkey_cooldown=30"},
        {"name": "@ClearHotkeys"},
        {"name": ""},
        {"name": ""},
    ]
    stored = [body for method, path, body in case.calls if method == "POST" and path == PREFIX + "/" + DESKTOP]
    assert len(stored) == 2 and stored[0]["param"][18][36] == 703
    assert stored[1] == {"effect": "CHROMA_STATIC", "param": {"color": 1}}
    draws = direct_frames(case)
    assert len(draws) == 21
    for (name, body), device, count in zip(draws[:3], ["chromalink", "headset", "mousepad"], [5, 5, 15]):
        assert name == device and body == {"effect": "CHROMA_CUSTOM", "param": list(range(1, count + 1))}
    assert draws[3][0] == "keyboard" and draws[3][1]["param"][5][21] == 132
    assert draws[4][0] == "keypad" and draws[4][1]["param"][3][4] == 20
    assert draws[5][0] == "mouse" and draws[5][1]["param"][8][6] == 63
    for i, rows, cols, expected, effect in [
        (6, 8, 24, 0, "CHROMA_CUSTOM2"),
        (7, 6, 22, 0x01010203, "CHROMA_CUSTOM_KEY"),
        (8, 8, 24, 0x01010203, "CHROMA_CUSTOM2"),
    ]:
        name, body = draws[i]
        assert name == "keyboard" and body["effect"] == effect
        assert body["param"]["color"][rows - 1][cols - 1] == rows * cols
        assert body["param"]["key"][2][3] == expected
    for (name, body), device, value in zip(draws[9:-2], [*CLASSES, "chromalink", "mouse", DESKTOP, DESKTOP],
                                          [1] * 6 + [5, 6, 7, 8]):
        assert name == device and body == {"effect": "CHROMA_STATIC", "param": {"color": value}}
    assert draws[-2:] == [("mousepad", {"effect": "CHROMA_NONE"}), (DESKTOP, {"effect": "CHROMA_NONE"})]


def animation(case):
    draws = direct_frames(case)
    assert draws[0][0] == "keyboard" and draws[0][1]["effect"] == "CHROMA_CUSTOM_KEY"
    assert draws[0][1]["param"]["color"][5][21] == 13
    assert draws[0][1]["param"]["key"][2][3] == 0x01000102
    assert draws[1][1]["param"]["color"][5][21] == 14
    assert draws[1][1]["param"]["key"][2][3] == 0
    assert any(name == "keyboard" and body["effect"] == "CHROMA_CUSTOM2"
               and body["param"]["color"][7][23] == 39 for name, body in draws)
    assert draws[-1] == (DESKTOP, {"effect": "CHROMA_NONE"})
    times = case.link_frames
    assert len(times) >= 2
    assert (times[-1] - times[0]) >= (len(times) - 1) * 0.03, times
    assert all(body["param"] == [0, 0, 0, 0, 91] for name, body in draws if name == "chromalink")


def exports(root, instance):
    def clip(index):
        count = (5, 5, 15, 132, 20, 63, 192)[index]
        first, last = [0x563412] * count, [0x234567] * count
        if index == 3:
            first[0], last[-1] = 0, 0x030201
        elif index == 6:
            first[25], last[6 * 24 + 22] = 0, 0x030201
        data = struct.pack("<IBBI", 1, int(index >= 3), index if index < 3 else index - 3, 2)
        return data + b"".join(struct.pack(f"<f{count}I", .5, *frame) for frame in (first, last))

    with tempfile.TemporaryDirectory(prefix="export-") as folder:
        path = Path(folder) / "exports"
        path.mkdir()
        existing = {"existing.chroma": clip(2), "bad.chroma": b"not an animation"}
        for file, data in existing.items():
            (path / file).write_bytes(data)
        if os.name != "nt":
            (path / "link").symlink_to(path, target_is_directory=True)
            (path / "alias.chroma").symlink_to(path / "existing.chroma")
        assert not direct_frames(exercise(root, instance, "--export-files", cwd=folder))
        layouts = ("link", "headset", "mat", "keyboard", "keypad", "mouse", "extended")
        expected = {f"{k}.chroma": clip(i) for i, k in enumerate(layouts)}
        expected["blank.chroma"] = struct.pack("<IBBIf5I", 1, 0, 0, 1, .1, 0, 0, 0, 0, 0)
        expected["owner.chroma"] = expected["original.chroma"] = expected["blank.chroma"]
        expected["before.chroma"], expected["copy.chroma"] = clip(0), clip(2)
        timing = struct.pack("<IBBIf5I", 1, 0, 0, 2, .010, *([0x030201] * 5))
        expected["timing.chroma"] = expected["roundtrip.chroma"] = timing + struct.pack("<f5I", .125, 11, 12, 13, 14, 15)
        shorter = struct.pack("<IBBIf5I", 1, 0, 0, 1, .001, *([0x030201] * 5))
        saved = (path / "\u96ea.chroma").read_bytes()
        assert saved in (shorter, clip(1))
        expected["\u96ea.chroma"] = saved
        expected.update(existing)
        assert {p.name.lower(): p.read_bytes() for p in path.iterdir() if not p.is_symlink()} == expected
        assert list(Path(folder).iterdir()) == [path]


def numeric(root, instance):
    shots = direct_frames(exercise(root, instance, "--numeric"))
    colors = [[0] * 24 for _ in range(8)]
    colors[3][4], colors[7][23] = 77, 0x030201
    keys = [[0] * 22 for _ in range(6)]
    keys[2][3] = 0x01080706
    assert shots == [("keyboard", {"effect": "CHROMA_CUSTOM2", "param": {"color": colors, "key": keys}})]


def palette(root, instance):
    shots = direct_frames(exercise(root, instance, "--palette"))
    assert len(shots) == 3
    assert shots[0] == ("chromalink", {"effect": "CHROMA_CUSTOM", "param": [0x63504, 0, 0, 0, 0]})
    for index, flag in ((1, True), (2, False)):
        colors = [[0x030201] * 24 for _ in range(8)]
        keys = [[0] * 22 for _ in range(6)]
        if flag:
            keys[2][3] = 0x01000000
            keys[0][0] = 0x01000003
        else:
            colors[3][4] = 0
            colors[1][1] = 3
        assert shots[index] == ("keyboard", {"effect": "CHROMA_CUSTOM2",
                                             "param": {"color": colors, "key": keys}})


def editing(case):
    draws = direct_frames(case)
    assert len(draws) >= 7
    assert draws[0] == ("chromalink", {"effect": "CHROMA_CUSTOM", "param": [0, 0, 0, 0, 11]})
    for index, background, key in [(1, 0x010203, 0x01000000), (2, 0x040506, 0x01005678)]:
        name, body = draws[index]
        assert name == "keyboard" and body["effect"] == "CHROMA_CUSTOM_KEY"
        assert body["param"]["color"][2][3] == background
        assert body["param"]["key"][2][3] == key
        assert body["param"]["key"][3][2:5] == [0x01334455, 0x01001122, 0x01001122]
    name, body = draws[3]
    assert name == "keyboard" and body["effect"] == "CHROMA_CUSTOM2"
    assert body["param"]["color"][7][23] == 19
    assert body["param"]["color"][3][4] == 0x13579b
    assert body["param"]["key"][2][3] == 0x01abcdef
    assert draws[4:7] == [draws[1], draws[0], draws[3]]


def editor(root, instance):
    scratch = Path(CLIENT).resolve().parent if os.name == "nt" else None
    with tempfile.TemporaryDirectory(prefix="editor-", dir=scratch) as temp:
        folder = Path(temp)
        clip = (struct.pack("<IBBI", 1, 0, 0, 2) + struct.pack("<f5I", 60, 1, 2, 3, 4, 5)
                + struct.pack("<f5I", 60, 6, 7, 8, 9, 10))
        files = {"template.chroma": clip, "copy.chroma": b"leave this file intact"}
        for name, data in files.items():
            (folder / name).write_bytes(data)
        case = exercise(root, instance, "--editor", cwd=temp)
        assert {p.name: p.read_bytes() for p in folder.iterdir()} == files

    def frames_only(case):
        # Every request apart from discovery, registration, heartbeats,
        # and teardown must be one of the explicit paints below.
        admin = {("GET", ROOT), ("POST", ROOT), ("DELETE", PREFIX), ("PUT", PREFIX + "/heartbeat")}
        return [(m, path, body) for m, path, body in case.calls if (m, path) not in admin]

    def link(colors):
        return ("PUT", PREFIX + "/chromalink", {"effect": "CHROMA_CUSTOM", "param": colors})

    def keyboard(colors, keys):
        return ("PUT", PREFIX + "/keyboard", {
            "effect": "CHROMA_CUSTOM2", "param": {"color": colors, "key": keys}
        })

    grid = [[0x010101] * 24 for _ in range(8)]
    grid[3][4] = 0x0b0c0d
    keys = [[0] * 22 for _ in range(6)]
    keys[1][1:3] = [0x010000aa, 0x010000aa]
    keys[2][3:5] = [0x01000000, 0xff00ff00]
    keys[3][0:2] = [0x010000cc, 0x010000cc]
    drawn = keyboard(grid, keys)
    assert frames_only(case) == [
        link([1, 2, 3, 4, 5]), link([1, 2, 44, 4, 5]), link([6, 7, 8, 9, 10]), drawn, drawn
    ]
    pressure = exercise(root, instance, "--editor-bounds")
    assert frames_only(pressure) == [keyboard([[23] * 24] * 8, [[0] * 22] * 6)]
    concurrent = exercise(root, instance, "--editor-concurrent")
    assert frames_only(concurrent) == [link([5] * 5)]


def editor_dialog(root, instance):
    # Each GET consumes one scripted status. All PUT bodies must match a
    # validated animation exactly, including offsets and the final remainder.
    block = 256 * 1024
    token = 0xffffffff
    ready = {"result": 0, "ready": True, "open": False, "token": token}
    grant = ("GET", None, ready)
    closed = ("GET", None, dict(ready, ready=False, token=0))
    opened = ("GET", None, dict(ready, ready=False, token=0, open=True))

    def transfer(data, play, key=token):
        for start in range(0, len(data), block):
            part = data[start:start + block]
            end = start + len(part)
            body = {"token": key, "offset": start, "size": len(data), "play": play,
                    "data": part.hex().upper()}
            yield "PUT", body, {"result": 0, "received": end, "open": end == len(data)}

    def strip(count, seconds=0.0):
        return struct.pack("<IBBI", 1, 0, 0, count) + struct.pack("<f5I", seconds, 1, 2, 3, 4, 5) * count

    # Distinct keyboard colors span four blocks, beyond the client's
    # playback limits. The last clip also checks the exact host frame cap.
    header = struct.pack("<IBBI", 1, 1, 3, 1025)
    keyboard = header + b"".join(struct.pack("<f192I", 0.125, *([n] * 192)) for n in range(1025))
    link = strip(32768)
    scratch = Path(CLIENT).resolve().parent if os.name == "nt" else None
    with tempfile.TemporaryDirectory(prefix="dialog-", dir=scratch) as temp:
        folder = Path(temp)
        (folder / "folder").mkdir()
        (folder / "receive.chroma").write_bytes(keyboard)
        (folder / "雪 🎨.CHROMA").write_bytes(link)
        bad = {
            "bad-version.chroma": bytes(4) + link[4:],
            "bad-tag.chroma": header[:5] + b"\xff" + keyboard[6:],
            "unsupported.chroma": struct.pack("<IBBIf5I", 1, 0, 1, 1, 1, 1, 2, 3, 4, 5),
            "empty.chroma": strip(0),
            "invalid-count.chroma": header[:6] + b"\xff" * 4,
            "over-limit.chroma": strip(32769),
            "trailing.chroma": strip(1) + b"!",
            "short.chroma": strip(1)[:-1],
            "reserved.chroma": keyboard[:-1] + b"\x01",
            "nan.chroma": strip(1, float("nan")),
            "negative.chroma": strip(1, -1),
            "long.chroma": strip(2, 1801),
            "receive.bin": strip(1),
        }
        for name, data in bad.items():
            (folder / name).write_bytes(data)
        with (folder / "oversize.chroma").open("wb") as f:
            f.truncate(16 * 1024 * 1024 + 1)
        if os.name == "posix":
            (folder / "alias.chroma").symlink_to("receive.chroma")

        def run(mode, script):
            case = exercise(root, instance, mode, cwd=temp, editor_script=script)
            classes = ["keyboard", "chromalink"] if mode == "--editor-files" else ["keyboard"]
            assert case.calls[1][2] == {"title": "Editor test", "device_supported": classes,
                                        "category": "game", "unsynapsed_editor": 1, "unsynapsed_routing": 1,
                                        "unsynapsed_haptics": 1, "unsynapsed_reactive": 1}

        run("--editor-dialog", [closed] * 3 + [grant, *transfer(keyboard, True)] +
            [opened] * 3 + [closed] * 3)
        # No PUT for any malformed file, disallowed path or null pointer.
        run("--editor-files", [grant] * (len(bad) + 4) + [
            grant, *transfer(keyboard, False),
            ("GET", None, dict(ready, token=7)), *transfer(link, False, 7),
            ("GET", None, dict(ready, token=8)), *transfer(link, True, 8),
        ])
        for reply in [
            {"result": 87}, dict(ready, token=0), dict(ready, token=0x100000000),
            dict(ready, ready=False), dict(ready, ready=1), dict(ready, open=True),
            dict(ready, unexpected=True), {"result": 0, "ready": True, "token": token},
        ]:
            run("--editor-denied", [("GET", None, reply)])
        parts = list(transfer(keyboard, False))
        for index, change in [
            (0, {"result": 87}), (0, {"open": True}), (0, {"received": block - 1}),
            (1, {"received": block}), (1, {"unexpected": True}), (-1, {"open": False}),
        ]:
            verb, body, ack = parts[index]
            run("--editor-denied", [grant, *parts[:index], (verb, body, {**ack, **change})])
        assert (folder / "receive.chroma").read_bytes() == keyboard
        assert (folder / "雪 🎨.CHROMA").read_bytes() == link


def device_state(root, instance):
    # Named preload settings must not open a file, even when it exists.
    with tempfile.TemporaryDirectory() as temp:
        data = struct.pack("<IBBIf5I", 1, 0, 0, 1, 60, 1, 2, 3, 4, 5)
        (Path(temp) / "unused.chroma").write_bytes(data)
        case = exercise(root, instance, "--device-state", cwd=temp)

    def strip(device, colors):
        return device, {"effect": "CHROMA_CUSTOM", "param": colors}

    blank = {"color": [[0] * 24] * 8, "key": [[0] * 22] * 6}
    assert direct_frames(case) == [
        strip("chromalink", [6, 7, 8, 9, 10]),
        strip("chromalink", [11, 12, 13, 14, 15]),
        strip("chromalink", [42, 12, 13, 14, 15]),
        strip("chromalink", [1, 2, 3, 4, 5]),
        strip("headset", [55] * 5),
        strip("headset", [12] * 5),
        ("keyboard", {"effect": "CHROMA_CUSTOM2", "param": blank}),
        strip("chromalink", [0] * 5),
    ]


def reactive_effects(root, instance):
    admin = {("GET", ROOT), ("POST", ROOT), ("DELETE", PREFIX), ("PUT", PREFIX + "/heartbeat")}
    old = exercise(root, instance, "--reactive-old")
    assert not [call for call in old.calls if call[:2] not in admin]
    case = exercise(root, instance, "--reactive")

    def pulse(duration, color):
        return {"effect": "CHROMA_REACTIVE", "param": {"duration": duration, "color": color}}

    def mouse(led):
        return {"effect": "USC_MOUSE_LED", "param": {"led": led, "value": pulse(3, 0x8001)}}

    assert [call for call in case.calls if call[:2] not in admin] == [
        ("PUT", PREFIX + "/keyboard", pulse(1, 255)),
        ("PUT", PREFIX + "/keypad", pulse(2, 0xff0000)),
        ("PUT", PREFIX + "/mouse", pulse(3, 0x8001)),
        ("PUT", PREFIX + "/mouse", mouse(1)),
        ("POST", PREFIX + "/mouse", mouse(17)),
        ("PUT", PREFIX + "/effect", {"id": EFFECT_ID}),
        ("DELETE", PREFIX + "/effect", {"id": EFFECT_ID}),
        ("PUT", PREFIX + "/" + MODEL, pulse(1, 0xfedcba)),
    ]


def legacy_effects(root, instance):
    case = exercise(root, instance, "--legacy-effects")

    def led(index, effect):
        return {"effect": "USC_MOUSE_LED", "param": {"led": index, "value": effect}}

    def wave(direction):
        return {"effect": "CHROMA_WAVE", "param": {"direction": direction}}

    pair = {"effect": "CHROMA_BREATHING", "param": {"type": 1, "color1": 255, "color2": 0xff0000}}
    random = {"effect": "CHROMA_BREATHING", "param": {"type": 2}}
    single = {"effect": "CHROMA_BREATHING", "param": {"color": 255}}
    static = {"effect": "CHROMA_STATIC", "param": {"color": 255}}
    spectrum = {"effect": "CHROMA_SPECTRUMCYCLING"}
    assert ("POST", PREFIX + "/mouse", led(2, static)) in case.calls
    assert direct_frames(case) == [
        ("keyboard", pair), ("keyboard", spectrum), ("keyboard", wave(1)),
        ("mousepad", random), ("mousepad", spectrum), ("mousepad", wave(2)),
        ("keypad", pair), ("keypad", spectrum), ("keypad", wave(1)),
        ("headset", single), ("headset", spectrum),
        ("mouse", static), ("mouse", led(1, {"effect": "CHROMA_NONE"})),
        ("mouse", led(2, {"effect": "CHROMA_BLINKING", "param": {"color": 255}})),
        ("mouse", led(1, spectrum)), ("mouse", spectrum),
        ("mouse", wave(1)), ("mouse", wave(2)),
        ("mouse", led(3, single)), ("mouse", pair), ("mouse", led(17, random)),
    ]


def timeline(root, instance):
    case = exercise(root, instance, "--timeline")

    def strip(first):
        return "chromalink", {"effect": "CHROMA_CUSTOM", "param": first}

    def keyboard(top_left, bottom_right, key, legacy):
        grid = [[0] * 24 for _ in range(8)]
        grid[0][0], grid[-1][-1] = top_left, bottom_right
        keys = [[0] * 22 for _ in range(6)]
        keys[0][0] = key
        keys[2][3:6] = [legacy, 0x00334455, 0x01000000]
        return "keyboard", {"effect": "CHROMA_CUSTOM2", "param": {"color": grid, "key": keys}}

    # Only the two plays and three previews paint. Verify the full grids
    # after preloading, including both forms of the enabled key flag.
    assert direct_frames(case) == [
        strip([6, 7, 8, 9, 10]), strip([5, 4, 3, 2, 1]),
        keyboard(0x014581, 0xf10501, 0x01555557, 0xff010305),
        keyboard(0x790301, 0x012340, 0x012b2b2b, 0xff010203),
        keyboard(0, 0, 0x01000000, 0xff000000),
    ]


def premade(root, instance):
    def plane(value):
        return struct.pack("<f132I", 60, *([0] * 131), value)

    data = struct.pack("<IBBI", 1, 1, 0, 2) + plane(17) + plane(0x123456)
    # POSIX fixtures include a FIFO. On WSL the build tree may live on
    # a Windows volume that cannot represent one.
    scratch = Path(CLIENT).resolve().parent if os.name == "nt" else None
    with tempfile.TemporaryDirectory(prefix="clips-", dir=scratch) as temp:
        clips = Path(temp) / "clips"
        clips.mkdir()
        name = "雪 🎨.CHROMA"
        (clips / name).write_bytes(data)
        (clips / "no.bin").write_bytes(data)
        (clips / "trailing.chroma").write_bytes(data + b"!")
        (clips / "large.chroma").write_bytes(bytes(790539))
        (clips / "folder.chroma").mkdir()
        if os.name == "posix":
            (clips / "alias.chroma").symlink_to(name)
            (Path(temp) / "alias").symlink_to("clips", target_is_directory=True)
            os.mkfifo(clips / "fifo.chroma")
        case = exercise(root, instance, "--premade", cwd=temp)

    # No file path, packed name, duration, source bytes or arbitrary request
    # can leave this process. Only the two known frame shapes are emitted.
    calls = [(method, path, body) for method, path, body in case.calls
             if (method, path) not in {("GET", ROOT), ("POST", ROOT),
                                       ("DELETE", PREFIX), ("PUT", PREFIX + "/heartbeat")}]
    first = ("PUT", PREFIX + "/chromalink", {"effect": "CHROMA_CUSTOM", "param": [1, 2, 3, 4, 5]})
    second = ("PUT", PREFIX + "/chromalink", {"effect": "CHROMA_CUSTOM", "param": [6, 7, 8, 9, 10]})
    assert calls[:4] == [first, first, second, second] and len(calls) == 6
    for (method, path, body), color in zip(calls[4:], [0x123456, 17]):
        grid = [[0] * 22 for _ in range(6)]
        grid[-1][-1] = color
        assert (method, path) == ("PUT", PREFIX + "/keyboard")
        assert body == {"effect": "CHROMA_CUSTOM_KEY", "param": {"color": grid, "key": [[0] * 22] * 6}}
    assert "NOT_AN_EVENT" not in str(case.calls) and ".CHROMA" not in str(case.calls)


def playback(root, instance):
    # Independent v1 fixtures and expected wire shapes. No samples from
    # games or vendor software, and no path, duration or raw file on the wire.
    def clip(kind, device, count, color, frames=1):
        header = struct.pack("<IBBI", 1, kind, device, frames)
        frame = struct.pack(f"<f{count}I", 60 if frames == 1 else 0.1, *([color] * count))
        return header + frame * frames

    def strip(device, *colors):
        return device, {"effect": "CHROMA_CUSTOM", "param": list(colors)}

    def grid(device, rows, cols, color):
        param = [[color] * cols] * rows
        effect = "CHROMA_CUSTOM2" if device == "mouse" else "CHROMA_CUSTOM"
        if device == "keyboard":
            param = {"color": param, "key": [[0] * 22] * 6}
            effect = "CHROMA_CUSTOM2" if rows == 8 else "CHROMA_CUSTOM_KEY"
        return device, {"effect": effect, "param": param}

    scratch = Path(CLIENT).resolve().parent if os.name == "nt" else None
    with tempfile.TemporaryDirectory(prefix="sets-", dir=scratch) as temp:
        folder = Path(temp) / "sets"
        folder.mkdir()
        for prefix in ["雪", "wrong", "broken", "folder"]:
            (folder / f"{prefix}_ChromaLink.chroma").write_bytes(clip(0, 0, 5, 11))
        (folder / "雪_Keyboard.chroma").write_bytes(clip(1, 3, 192, 22))
        (folder / "wrong_Mouse.chroma").write_bytes(clip(0, 1, 5, 99))
        (folder / "broken_Keyboard.chroma").write_bytes(clip(1, 0, 132, 90) + b"!")
        (folder / "folder_Headset.chroma").mkdir()
        (folder / "over_ChromaLink.chroma").write_bytes(clip(0, 0, 5, 30, 1024))
        (folder / "over_Headset.chroma").write_bytes(clip(0, 1, 5, 31, 1024))
        layouts = [
            ("ChromaLink", 0, 0, 5), ("Headset", 0, 1, 5), ("Keyboard", 1, 0, 132),
            ("Keypad", 1, 1, 20), ("Mouse", 1, 2, 63), ("Mousepad", 0, 2, 15),
        ]
        for color, (name, kind, device, count) in enumerate(layouts, 1):
            (folder / f"full_{name}.chroma").write_bytes(clip(kind, device, count, color))

        def draws(mode):
            case = exercise(root, instance, mode, cwd=temp)
            assert not any("sets/" in str(body) or ".chroma" in str(body) for _, _, body in case.calls)
            return direct_frames(case)

        link = strip("chromalink", *([11] * 5))
        edit = strip("chromalink", 99, 11, 11, 11, 11)
        packed = strip("headset", 1, 2, 3, 4, 5)
        keyboard = grid("keyboard", 8, 24, 22)
        full = [strip("chromalink", *([1] * 5)), strip("headset", *([2] * 5)),
                grid("keyboard", 6, 22, 3), grid("keypad", 4, 5, 4),
                grid("mouse", 9, 7, 5), strip("mousepad", *([6] * 15))]
        assert draws("--composite") == [
            grid("mouse", 9, 7, 0), edit, packed, keyboard, grid("keyboard", 6, 22, 0),
            edit, packed, keyboard, link, keyboard, *full, packed, link,
        ]
        foreground = strip("chromalink", 77, 0, 0, 0, 0)
        assert draws("--idle") == [
            link, foreground, link, foreground, link, foreground,
            link, keyboard, link, keyboard, link, keyboard,
            ("chromalink", {"effect": "CHROMA_NONE"}), keyboard, link,
        ]
        assert draws("--playback-error") == [full[0], full[1], full[1], full[1]]

    keys, wide = grid("keyboard", 6, 22, 0), grid("keyboard", 8, 24, 0)
    start = [strip("chromalink", *([0] * 5)), keys, wide, keys, wide]

    def paint(path, color=19):
        return path, {"effect": "CHROMA_STATIC", "param": {"color": color}}

    end = [paint("keyboard"), wide, paint(DESKTOP)]
    for old in [True, False]:
        case = exercise(root, instance, "--mixed-old" if old else "--mixed")
        assert case.calls[1][2]["unsynapsed_routing"] == 1
        # Idle resumes exactly once after explicit re-enable. A rejected
        # paint or unknown mask cannot terminate or restart a clip.
        extra = [] if old else [keys, wide, keys, *(paint(MODEL, c) for c in range(1, 5))]
        assert direct_frames(case) == [*start, paint(MODEL), *extra, *end]

    cycle = exercise(root, instance, "--idle-cycle")
    assert len(cycle.link_frames) >= 3
    assert cycle.link_frames[-1] - cycle.link_frames[0] >= 0.045 * (len(cycle.link_frames) - 1)
    for i, draw in enumerate(direct_frames(cycle)):
        start = 1 if i % 2 == 0 else 6
        assert draw == strip("chromalink", *range(start, start + 5))


def notifications(root, instance):
    # A message-only window belonging to this fixture, not the client.
    # The client must reject the HWND without attempting to notify it.
    import ctypes
    from ctypes import wintypes
    user = ctypes.WinDLL("user32", use_last_error=True)
    create = user.CreateWindowExW
    create.argtypes = [wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
                       ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.HWND,
                       wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID]
    create.restype = wintypes.HWND
    user.DestroyWindow.argtypes = [wintypes.HWND]
    foreign = create(0, "STATIC", "", 0, 0, 0, 0, 0, wintypes.HWND(-3), None, None, None)
    if not foreign:
        raise ctypes.WinError()
    try:
        exercise(root, instance, "--notifications", extra=[str(foreign)])
    finally:
        if not user.DestroyWindow(foreign):
            raise ctypes.WinError()


subprocess.run([CLIENT, "--exports", PRODUCTION], check=True, timeout=5)
with serve() as root, serve() as instance:
    with tempfile.TemporaryDirectory() as folder:
        data = struct.pack("<IBBIf5I", 1, 0, 0, 1, 60, 1, 2, 3, 4, 5)
        (Path(folder) / "private.chroma").write_bytes(data)
        labels = exercise(root, instance, "--labels", cwd=folder)
    assert [call for call in labels.calls if call[1] == PREFIX + "/event"] == [
        ("POST", PREFIX + "/event", {"name": "@Idle_Red"})
    ]
    assert direct_frames(labels) == [
        ("chromalink", {"effect": "CHROMA_CUSTOM", "param": [1, 2, 3, 4, 5]})
    ]
    assert labels.calls.count(("DELETE", PREFIX, None)) == 2
    assert "private" not in str(labels.calls) and "Unapproved" not in str(labels.calls)
    subset = exercise(root, instance, "--subset")
    assert subset.calls[1][2]["title"] == "Cooperative subset"
    assert [call for call in subset.calls if call[1] == PREFIX + "/event"] == [
        ("POST", PREFIX + "/event", {"name": "@Idle_Red"})
    ]
    assert subset.calls.count(("DELETE", PREFIX, None)) == 1
    frames(exercise(root, instance, "--contract"))
    demo = exercise(root, instance, "--demo")
    assert ("GET", PREFIX + "/" + MODEL, None) in demo.calls
    assert ("POST", PREFIX + "/event", {"name": "Test\\Event"}) in demo.calls
    assert not any(body["name"] == "" for _, path, body in demo.calls if path == PREFIX + "/event")
    layers(root, instance)
    queries = exercise(root, instance, "--query")
    assert all(("GET", path, None) in queries.calls for path in QUERIES)
    assert all(method == "GET" and data is None for method, path, data in queries.calls if "/devid=" in path)
    assert not direct_frames(queries)
    for mode, expected in [("--selectors", 36), ("--bad-selectors", 9)]:
        case = exercise(root, instance, mode)
        assert case.queries == expected and not direct_frames(case)
        assert case.calls.count(("GET", PREFIX + "/status", None)) == expected
    plugin(exercise(root, instance, "--plugin"))
    animation(exercise(root, instance, "--animation"))
    premade(root, instance)
    playback(root, instance)
    legacy_effects(root, instance)
    reactive_effects(root, instance)
    timeline(root, instance)
    device_state(root, instance)
    if os.name == "nt":
        notifications(root, instance)
    case = exercise(root, instance, "--forwarding")
    assert [body["name"] for method, path, body in case.calls if path == PREFIX + "/event"] == [
        "@Red_Solid_Chroma;hotkeys=W,A,S,D", "Unmapped_Lighting_Event",
    ]
    assert len(case.link_frames) == 1
    exports(root, instance)
    numeric(root, instance)
    palette(root, instance)
    editing(exercise(root, instance, "--editing"))
    editor(root, instance)
    editor_dialog(root, instance)
    assert len(exercise(root, instance, "--animation-error").link_frames) == 3
    bounds = exercise(root, instance, "--bounds")
    assert len(bounds.link_frames) == 1 and bounds.calls.count(("DELETE", PREFIX, None)) == 2
    limits = exercise(root, instance, "--limits")
    assert limits.calls[1][2] == {
        "title": "x" * 63 + "🎨", "category": "application", "device_supported": ["keyboard", "chromalink"],
        "unsynapsed_editor": 1, "unsynapsed_routing": 1, "unsynapsed_reactive": 1,
    }
    assert ("POST", PREFIX + "/event", {"name": "a" * 128}) in limits.calls
    assert not any(path == PREFIX + "/mouse" for _, path, _ in limits.calls)
    exercise(root, instance, "--bad-id")
    exercise(root, instance, "--bad-status")
    exercise(root, instance, "--lost")
    for name, error in [
        ("full", 8), ("foreign", 1062), ("oversize", 13), ("malformed", 13),
        ("redirect", 13), ("wrong-port", 13), ("wrong-host", 13), ("wrong-path", 13),
        ("bad-tick", 13), ("duplicate", 13), ("stall", 1235),
    ]:
        exercise(root, instance, name, error)

    reloads = exercise(root, instance, "--reload")
    assert reloads.calls.count(("DELETE", PREFIX, None)) == 8
    parallel = exercise(root, instance, "--concurrent")
    colors = [body["param"]["color"] for method, path, body in parallel.calls
              if method == "PUT" and path == PREFIX + "/keypad"]
    assert len(colors) == 1080
    for lane in range(6):
        assert [color % 1000 for color in colors if color // 1000 == lane] == list(range(180))
    exercise(root, instance, "--heartbeat-failure")
    idle = exercise(root, instance, "--lifetime")
    assert len(idle.beats) >= 6 and idle.beats[-1] - idle.beats[0] >= 10
    assert all(data == {"foreground": True} for _, path, data in idle.calls if path.endswith("/heartbeat"))
print("Native loopback tests passed")
