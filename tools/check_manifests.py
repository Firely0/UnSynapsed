"""Compare local Synapse manifests with the catalog and, optionally, a prior capture."""

import argparse
import hashlib
import json
import re
import stat
from collections import defaultdict
from pathlib import Path

DEVICES = Path(__file__).resolve().parents[1] / "devices"
IDS = ("productId", "wiredId", "bleId", "dongleId", "xBoxId", "psModeIds", "monitorPortIds")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def number(value, low=0):
    require(type(value) is int and low <= value <= 65535, "invalid numeric device field")
    return value


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        # Some vendor files repeat an identical layout. Never pick between conflicting copies.
        for key, value in pairs:
            require(digest(result[key]) == digest(value), "conflicting field in JSON")
    return result


def load(root, relative, *, index=False):
    # Only fixed names and validated integers from the dashboard form paths.
    path = root / relative
    require(path.resolve().is_relative_to(root), f"{relative} escapes capture")
    try:
        info = path.stat()
    except FileNotFoundError:
        if not index:
            return None
        raise
    require(stat.S_ISREG(info.st_mode), f"expected a file at {relative}")
    limit = 32 * 1024 * 1024
    require(info.st_size <= limit, f"oversize file at {relative}")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    require(len(data) <= limit, f"oversize file at {relative}")
    try:
        doc = json.loads(data, object_pairs_hook=unique_object)
    except (ValueError, RecursionError) as e:
        raise ValueError(f"invalid JSON at {relative}") from e
    require(isinstance(doc, list if index else dict), f"unexpected JSON at {relative}")
    return doc


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, allow_nan=False).encode()).hexdigest()


def rows(path):
    for line in path.read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#"):
            yield line.split("\t")


def inventory(devices):
    catalog = {int(pid, 16): (int(model, 16), variant)
               for pid, model, variant, *_ in rows(devices / "catalog.tsv")}
    frames, previews = {}, {}
    for labels, transport, height, width, *details in rows(devices / "leds.tsv"):
        if transport == "frame":
            pixels = set()
            if len(details) == 2:
                for cell in details[1].split():
                    visual, *_, addresses = cell.split(":")
                    for addr in addresses.split(","):
                        pixels.add((divmod(int(visual, 16), 256), divmod(int(addr, 16), 32)))
            for label in labels.split(","):
                pid, layout = label.split(".")
                frames[int(pid, 16), int(layout)] = ((int(height), int(width)), pixels)
        elif transport == "preview":
            require(height == width == "0", "preview has device dimensions")
            cells = set()
            for cell in details[1].split():
                visual, zone, scan, *_, addresses = cell.split(":")
                require(addresses == "-", "preview has LED addresses")
                cells.add((divmod(int(visual, 16), 256), int(zone, 16), int(scan, 16)))
            for label in labels.split(","):
                pid, layout = label.split(".")
                previews[int(pid, 16), int(layout)] = cells
    return catalog, frames, previews


def still_inventory(devices):
    # One-shot pictures never declare streaming capability. Keep the
    # actual wiring separate from the address-free Studio preview.
    stills = {}
    for labels, height, width, order in rows(devices / "led-stills.tsv"):
        h, w = int(height), int(width)
        require(h > 0 and w > 0 and h * w == len(order.split()), "invalid still dimensions")
        pixels = {(divmod(int(cell, 16), 256), divmod(index, w))
                  for index, cell in enumerate(order.split()) if cell != "-"}
        require(pixels and len({pos for pos, _ in pixels}) == len(pixels), "ambiguous still cells")
        for label in labels.split(","):
            pid, layout, edition = label.split(".")
            key = int(pid, 16), int(layout), int(edition)
            require(key not in stills, "duplicate still layout")
            stills[key] = ((h, w), pixels)
    return stills


def dashboard(root):
    models = {}
    owners = defaultdict(set)
    for row in load(root, "dashboard/AvailableDevices.json", index=True):
        require(isinstance(row, dict), "expected a product")
        model = number(row["productId"], 1)
        require(model not in models, f"duplicate product {model:04X}")
        models[model] = defaultdict(set)
        for key in IDS:
            values = row.get(key, [])
            for pid in values if isinstance(values, list) else [values]:
                models[model][number(pid, 1)].add(key)
                owners[pid].add(model)
    require(models, "empty dashboard")
    return models, owners


def middleware(doc, model, guides):
    fw = doc.get("latestFirmwareInfo") or {}
    resources = doc.get("resourceManifest") or {}
    require(isinstance(fw, dict) and isinstance(resources, dict), "invalid product metadata")
    guide = fw.get("guide", "")
    require(isinstance(guide, str), "invalid guide")
    if guide.strip():
        guides[guide.strip()].add(model)
    files = []
    for item in resources.get("resources", []):
        sha = item["sha256"]
        require(re.fullmatch("[a-fA-F0-9]{64}", sha), "invalid resource checksum")
        size = item["size"]
        require(type(size) is int and size > 0, "invalid resource size")
        files.append((digest(item["url"]), sha.lower(), size))
    editions = sorted(number(e) for e in doc.get("editionId", [0]))
    require(len(editions) <= 256 and len(set(editions)) == len(editions), "invalid editions")
    return editions, {"firmware": digest(fw), "resources": digest(sorted(files)),
                      "editions": editions, "version": digest(doc.get("version"))}


# Pin the independently checked shape. Only the lower of these two
# positions has a key assignment or selectable shape in those drawings.
# A changed drawing requires another review even if LedMatrix is identical.
JIS_ENTER = {
    (0x021E, 0): "68d715586b37c120f02aabe837a948162c9cc5cd65f6de04563145a6b7c44697",
    (0x0221, 0): "e86f6632784debe3b4fcdf8d90c0f0d553a1327fae22557636f4ee213ec92e70",
    (0x0221, 129): "e86f6632784debe3b4fcdf8d90c0f0d553a1327fae22557636f4ee213ec92e70",
}

# The embedded physical maps identify other devices. Pin the parent
# selection diagrams and the corresponding reviewed (position, region,
# scan) triples independently. No nested address is used by these rows.
SELECTIONS = {
    0x02E3: (1, {0},
             "6f11b886b25077d3030af865cf99be51b81175ac4826399309857f18f79e4056",
             "cdfa7ec3f35d0a7474e93dfbc0451bcc5650ee128ac666117950c8ee078c471f"),
    0x0574: (0, {0, 128, 129, 131},
             "93979f6916a152fdc7f66ab03dc21bb7c123c88b8fa538c38763b29e1eeb7f0e",
             "48b96ea903795caa7b9b391715f63ac0ff75b5631dfefdd65da35bb4865c5f2a"),
}


def drawing_matches(doc, edition, layout, shape):
    sprite = doc.get("svg", {}).get(f"svg_{edition}_{layout}")
    return isinstance(sprite, str) and hashlib.sha256(sprite.encode()).hexdigest() == shape


def joined_enter(doc, pid, edition, layout):
    shape = JIS_ENTER.get((pid, edition))
    if not shape or (layout["VID"], layout["PID"], layout["EID"], layout["Layout"]) != (
            0x1532, pid, edition, 12):
        return False
    if not drawing_matches(doc, edition, 12, shape):
        return False
    if (layout["DeviceMaxRow"], layout["DeviceMaxCol"],
            layout["MatrixMaxRow"], layout["MatrixMaxCol"]) != (6, 22, 7, 23):
        return False
    pair = ([2, 14], [3, 15])
    keys = [(k["MatrixPos"], k["InputType"], k["InputData"])
            for k in layout.get("LedInputMap", []) if k["MatrixPos"] in pair]
    return keys == [([3, 15], "kbd", [28, 0])] and not any(
        c["MatrixPos"] in pair for r in layout.get("LedRegion", []) for c in r["RegionMatrix"])


# These products reference separate drawings by filename. The matrices,
# scan codes and dimensions match on both USB connections. Recheck the
# original drawings whenever a file reference or its LED definition changes.
MINI_MAPS = {
    (1, 8, 9): "1867e77541b66bfbd02df81c31d35b6fd34062c041456d5c15399d5ce080136f",
    (3, 4, 6): "eb4e734d8200eb522c64cdda310172f503369770eb14e65ad9f1fa2f622446c8",
    (12,): "592b40acf4a098a314c00c4adcf0d9792eb9eeea30dd105febb4ca2ddce3bf97",
}


def mini_omissions(doc, pid, edition, index, layout):
    driver = {0x02F4: "rzDevice25", 0x02F5: "rzDevice25DualLinkKeyboard"}.get(pid)
    rz = doc.get("rzDeviceConfig", {})
    if (not driver or edition != 0
            or doc.get("isChromaStudioSupported") is not True
            or doc.get("sendLightingFrameToStorage") is not False
            or (rz.get("claimInterface"), rz.get("rzDeviceName")) != (3, driver)
            or (layout["PID"], layout["Layout"]) != (pid, index)
            or doc.get("svg", {}).get(f"svg_0_{index}") != f"756_0_{index}.svg"):
        return ()
    expected = next((h for ids, h in MINI_MAPS.items() if index in ids), None)
    if not expected or digest({k: v for k, v in layout.items() if k not in ("PID", "Layout")}) != expected:
        return ()
    # No selectable Insert above Delete. On ISO boards the unselectable
    # scan position of the apostrophe duplicates its one visible LED.
    skip = {((0, 15), (0, 15))}
    if index in (3, 4, 6):
        skip.add(((2, 12), (2, 11)))
    return skip


# The Elite's one media selector controls three LEDs on the base model
# and one on these editions. The V3 loses two hidden positions. Pin the
# complete numeric definitions and drawings together for each reviewed set.
BLACKWIDOW_MEDIA = {
    (0x0228, 128): ((2, 5, 8, 9, 11),
                    "db858332a157b93c623850e3dc534fe7abc977e80caa442de2dab4a6f7cc157e"),
    (0x0228, 129): ((2, 4, 5, 8, 9, 10, 11, 15, 16, 17, 18),
                    "d9a9c4e7f3376fed316e28bf3482bd3c2c9dbb42fe5e83adf9c414b355cd2516"),
    (0x024E, 128): ((1,),
                    "c91a29f2d767e797ce911a4e5085b804e7ad3316b955f34b9ccdb93a312aa09e"),
    (0x024E, 129): ((1, 7, 8, 9, 11, 12, 19),
                    "c95ec969bf0dc027f9a6bcaf9da9d9ec53c720c95a27086434b2a6bc85c2a544"),
    (0x024E, 130): ((1,),
                    "dc24d4422a9d5e0c7a779fb60bdf24008e7cf0564cb25698b45dd301ae39c494"),
    (0x024E, 132): ((1,),
                    "681c680e23d014025a0d1101a0e2a7ba8fe7fe7834a81eb2f2328bb51f895453"),
    (0x024E, 133): ((1,),
                    "609147308a3fdcb7dbcb5906ff52132f115fe9d04c9df39e7d5bc554367194e0"),
}


def regional_digest(doc, edition, indices):
    return digest([[doc["ledConfig"].get(f"ledConfig_{edition}_{i}"),
                    doc.get("svg", {}).get(f"svg_{edition}_{i}")] for i in indices])


def blackwidow_media(doc, pid, edition, frames):
    entry = BLACKWIDOW_MEDIA.get((pid, edition))
    driver = doc.get("rzDeviceConfig", {})
    if (not entry or doc.get("productId") != pid or doc.get("vendorId") != 0x1532
            or doc.get("isChromaStudioSupported") is not True
            or doc.get("sendLightingFrameToStorage") is not False
            or driver.get("rzDeviceName") != "rzDevice25"
            or driver.get("claimInterface") != (2 if pid == 0x0228 else 3)):
        return {}
    indices, fingerprint = entry
    if regional_digest(doc, edition, indices) != fingerprint:
        return {}
    omitted = {((0, 19), (0, 18)), ((0, 19), (0, 20))} if pid == 0x0228 else {
        ((0, 19), (0, 19)), ((0, 20), (0, 20))}
    reduced = {}
    for i in indices:
        wire = frames.get((pid, i))
        if not wire or wire[0] != (6, 22) or not omitted < wire[1]:
            return {}
        reduced[i] = (wire[0], wire[1] - omitted)
    return reduced


# Missing drawings can share a compiled outline with another region on
# the same product only when the complete numeric definitions agree.
# Keep the rows separate in leds.tsv to preserve playback eligibility.
REGIONAL_DRAWINGS = {
    0x024D: {1: (9,), 6: (4, 7)},
    0x026F: {3: (16,)},
    0x028F: {3: (13, 14)},
    0x0294: {3: (13, 14)},
    0x02A1: {3: (13, 14)},
    0x02A2: {3: (13, 14)},
    0x02A3: {3: (10, 20)},
    0x02A6: {1: (2,)},
    0x02CD: {4: (13, 14)},
    0x02CF: {1: (2,), 3: (7,)},
    0x02D0: {1: (8,)},
    0x02D4: {1: (2, 5, 8, 11, 19, 20, 21), 3: (10, 13, 14, 15, 17, 18)},
    0x02D8: {1: (8,)},
}


def regional_drawings_match(doc, pid):
    layouts = doc.get("ledConfig", {})
    shapes = doc.get("svg", {})
    for source, targets in REGIONAL_DRAWINGS[pid].items():
        ref = layouts.get(f"ledConfig_0_{source}")
        if (not ref or (ref.get("VID"), ref.get("PID"), ref.get("EID"), ref.get("Layout"))
                != (0x1532, pid, 0, source) or not shapes.get(f"svg_0_{source}")):
            return False
        for index in targets:
            if (shapes.get(f"svg_0_{index}")
                    or layouts.get(f"ledConfig_0_{index}") != dict(ref, Layout=index)):
                return False
    return True


# Pin the complete maps and selectors behind each repaired drawing.
# The zone-only Blade 15 diagrams have an Enter selector at (2, 14).
# Japanese punctuation follows the scan-code rows. The complete numeric
# tables of 024B and 024D match except for PID in all seven regions.
KEY_DRAWINGS = {
    0x0233: ((12,), "b27f00d13b333d95912e5cfee87cb351e0069606e4903e2c796957338b6933e7"),
    0x023A: ((12,), "9b3d478771f22cd1b492f01abc7971a5790631d0f50e017d5caba7c5039e84ca"),
    0x0240: ((12,), "b19cf3f285cc776421ef8c3f2a888c5c6213e619b06012b804e2fad05daf355a"),
    0x0245: ((3, 4, 6, 7, 12), "17f9087192ef0cb827e7e349301bfb92576c0e382ef339f7a564fff3496a56d4"),
    0x024B: ((1, 3, 4, 6, 7, 9, 12), "f5cc8b16b991a4076801f70b12b74a629b4075cbbc9e797be9713232aae3ab44"),
    0x024D: ((1, 3, 4, 6, 7, 9, 12), "fdc6b16b8de50648820d94dd472bbce295f88f1653fb8cb082757274e0ad03bf"),
    # The Huntsman TKL keeps its own key IDs and LED addresses. Its
    # right Shift shape matches layout 4 and its JIS drawing matches 02D0.
    0x02D0: ((12,), "4132aa9dea911821c4e3b2a37f6182ef4780079045d2056fbdea3bb79baa10f4"),
    0x02E5: ((4, 6, 12), "613639fe000acc86e58aac86309bae424ba2276790105f949b6f01b247bc3ca0"),
}


# On the BlackWidow V4 Pro the rest is one continuous row of twenty
# addresses. Layout 2 has every selector but omits the lamp shapes.
# Layouts 8 and 9 number them explicitly. Pin those three diagrams.
WRIST_DRAWINGS = "88bcfaa7daabc5cc87a5d5f26cf29c8827e58f0c0a3987eec6a3886556eef7ad"
WRIST_ORDER = ([(row, 0) for row in range(9, 13)]
               + [(13, col) for col in (*range(1, 12, 2), *range(14, 25, 2))]
               + [(row, 25) for row in range(12, 8, -1)])


def led_position(cell, key="MatrixPos"):
    coords = cell[key]
    require(isinstance(coords, list) and len(coords) == 2, "invalid LED position")
    return number(coords[0]), number(coords[1])


def wrist_rest_matches(doc, edition):
    layouts = doc.get("ledConfig", {})
    if edition in (0, 128):
        regions = (*range(1, 13), *range(15, 19))
        shapes = doc.get("svg", {})
        source = layouts.get(f"ledConfig_{edition}_9")
        if (not source or source.get("Layout") != 9
                or layouts.get(f"ledConfig_{edition}_2") != dict(source, Layout=2)
                or digest([shapes.get(f"svg_{edition}_{i}") for i in (2, 8, 9)]) != WRIST_DRAWINGS):
            return False
    elif edition in (129, 130):
        regions = (1,)
    else:
        return False
    expected = {(pos, (7, n)) for n, pos in enumerate(WRIST_ORDER)}
    for i in regions:
        layout = layouts.get(f"ledConfig_{edition}_{i}")
        if (not layout or (layout["VID"], layout["PID"], layout["EID"]) != (0x1532, 0x028D, edition)
                or (layout["DeviceMaxRow"], layout["DeviceMaxCol"],
                    layout["MatrixMaxRow"], layout["MatrixMaxCol"]) != (8, 24, 14, 26)):
            return False
        cells = ((led_position(c), led_position(c, "DevicePos")) for c in layout["LedMatrix"])
        rest = [(point, wire) for point, wire in cells if point[0] >= 9 or wire[0] == 7]
        if (len(rest) != len(expected) or set(rest) != expected
                or any(led_position(c)[0] >= 9 for c in layout.get("LedInputMap", []))
                or any(led_position(c)[0] >= 9 for r in layout.get("LedRegion", []) for c in r["RegionMatrix"])):
            return False
    return True


def light_positions(layout, size, wire, name, findings, skip=()):
    # Coordinates in the drawing and on the wire have different strides.
    # Repeating an identical record or using several LEDs for a single key
    # differs from assigning one wire address to two distinct visual cells.
    matrix = layout.get("LedMatrix", [])
    require(isinstance(matrix, list), "invalid LED matrix")
    if not matrix:
        if wire:
            findings.add(f"{name} missing LED addresses")
        return
    visual_size = (number(layout["MatrixMaxRow"]), number(layout["MatrixMaxCol"]))
    positions = set()
    owners = {}

    def position(cell, key, bounds):
        row, col = led_position(cell, key)
        if row >= bounds[0] or col >= bounds[1]:
            findings.add(f"{name} {key} outside {bounds[0]} x {bounds[1]}")
        return row, col

    for cell in matrix:
        visual = position(cell, "MatrixPos", visual_size)
        address = position(cell, "DevicePos", size)
        if (visual, address) in skip:
            # The canonical key must still match the wired table.
            continue
        if owners.setdefault(address, visual) != visual:
            findings.add(f"{name} multiple cells share LED {address}")
        positions.add((visual, address))
    if wire and wire[1] and wire[1] != positions:
        findings.add(f"{name} check visual-to-device addresses against active LEDs")


def board_headers(layout):
    # Only the two known ARGB rows may inform the 030A local editor.
    # Reject a missing or extra cell, a change of order or a visual alias
    # involving any other row. The third header in edition 129 is separate.
    zones = {0x80000003: 2, 0x80000004: 3}
    positions = {(row, i) for row in zones.values() for i in range(80)}
    seen = set()
    for cell in layout.get("LedMatrix", []):
        point, wire = led_position(cell), led_position(cell, "DevicePos")
        if point[0] in zones.values() or wire[0] in zones.values():
            if point != wire or point in seen:
                return False
            seen.add(point)
    regions = set()
    for region in layout.get("LedRegion", []):
        zone = region["RegionId"]
        require(type(zone) is int and 0 <= zone < 2**32, "invalid LED region")
        coords = [tuple(map(number, cell["MatrixPos"])) for cell in region["RegionMatrix"]]
        if zone in zones:
            if zone in regions or coords != [(zones[zone], i) for i in range(80)]:
                return False
            regions.add(zone)
        elif any(c in positions for c in coords):
            return False
    return seen == positions and regions == zones.keys()


def preview_cells(layout):
    # A group of LEDs can have a single visual position, for example a
    # laptop with one logical backlight. Ambiguous key bindings stay unset.
    def point(cell):
        row, col = cell["MatrixPos"]
        return number(row), number(col)

    def single(values):
        return next(iter(values)) if len(values) == 1 else 0

    cells = {point(c) for c in layout.get("LedMatrix", [])}
    regions, scans = defaultdict(set), defaultdict(set)
    for region in layout.get("LedRegion", []):
        zone = region["RegionId"]
        require(type(zone) is int and 0 <= zone < 2**32, "invalid LED region")
        if zone <= 255:
            for c in region["RegionMatrix"]:
                regions[point(c)].add(zone)
    for key in layout.get("LedInputMap", []):
        if key["InputType"] == "kbd" and len(cells) > 2 and len(key["InputData"]) == 2:
            code, flags = map(number, key["InputData"])
            if 1 <= code <= 127 and flags in (0, 2):
                scans[point(key)].add(code | (128 if flags == 2 else 0))
    return {(c, single(regions[c]), single(scans[c])) for c in cells}


def settings_only_headset(pid, edition, doc):
    # These driver families expose a setter without a verified owner
    # reader. A new lighting flag or connection must be reviewed before
    # adding a switch. The 056C.128 receiver names its parent class.
    billie = "AudioBillieT2"
    receiver = "AudioBillieT2Dongle"
    expected = {
        0x056B: (0x056B, 0, 5, billie),
        0x056C: (0x056B, 0x056C, 5, billie if edition == 128 else receiver),
        0x0574: (0, 0x0574, 3, "AudioMabelT3CDongle"),
        0x0587: (0x0587, 0, 5, billie),
        0x0588: (0x0587, 0x0588, 5, receiver),
    }
    if pid not in expected:
        return None
    config = doc.get("rzDeviceConfig")
    return isinstance(config, dict) and doc.get("isWDLSupported") is True and (
        doc.get("wiredProductId"), doc.get("dongleProductId"),
        config.get("claimInterface"), config.get("rzDeviceName")) == expected[pid]


def lighting(root, model, pid, edition, frames, previews, stills, findings):
    name = f"DeviceManifest_{pid}_{edition}.json"
    label = f"{model:04X}/{pid:04X}.{edition}"
    doc = load(root, f"products/{model}/mw/lighting-manifests/{name}")
    if doc is None:
        doc = load(root, f"lighting-engine/manifest/{name}")
    if doc is None:
        return None
    actual = number(doc["productId"], 1)
    vendor = number(doc["vendorId"], 1)
    if (vendor, actual) != (0x1532, pid):
        findings.add(f"{label} lighting file identifies {vendor:04X}:{actual:04X}")
        return {"identity": [vendor, actual]}
    # Being listed in Studio does not imply that a light accepts frames.
    if pid == 0x030C and doc.get("isHardwareEffectsOnly") is not True:
        findings.add(f"{label} recheck Key Light hardware-only effects")
    if pid in (0x030D, 0x030E, 0x030F, 0x0310, 0x0316, 0x0317) and doc.get("isHardwareEffectsOnly"):
        findings.add(f"{label} recheck Aether streaming support")
    if settings_only_headset(pid, edition, doc) is False:
        findings.add(f"{label} recheck the Windows Dynamic Lighting owner reader and connection")
    independent = SELECTIONS.get(pid)
    if independent:
        index, editions, shape, cells = independent
        if (model != pid or edition not in editions or (model, index) in frames
                or not drawing_matches(doc, edition, index, shape)
                or digest(sorted(previews.get((model, index), ()))) != cells):
            findings.add(f"{label} check the independent selection diagram and offline cells")
    config = doc.get("ledConfig", {})
    require(isinstance(config, dict), "invalid lighting layouts")
    if pid == model and edition == 0 and pid in REGIONAL_DRAWINGS and not regional_drawings_match(doc, pid):
        findings.add(f"{label} recheck regional drawing sources and input maps")
    if edition == 0 and pid in KEY_DRAWINGS:
        indices, fingerprint = KEY_DRAWINGS[pid]
        if model != pid or regional_digest(doc, edition, indices) != fingerprint:
            findings.add(f"{label} recheck regional key shapes, scans and LED addresses")
    if pid == 0x028D and (model != pid or not wrist_rest_matches(doc, edition)):
        findings.add(f"{label} check BlackWidow V4 Pro wrist rest order and selectors")
    reduced = {}
    if (pid, edition) in BLACKWIDOW_MEDIA:
        if model == pid:
            reduced = blackwidow_media(doc, pid, edition, frames)
        if not reduced:
            findings.add(f"{label} check BlackWidow media LEDs and connection")
    record = {"features": digest({k: v for k, v in doc.items() if isinstance(v, bool)})}
    for key, layout in config.items():
        if not key.startswith("ledConfig_"):
            continue
        require(re.fullmatch(r"ledConfig_[0-9]{1,5}_[0-9]{1,5}", key), "invalid layout key")
        if layout == {}:
            findings.add(f"{label} empty layout records")
            record[key] = "empty"
            continue
        size = (number(layout["DeviceMaxRow"]), number(layout["DeviceMaxCol"]))
        index = number(layout["Layout"])
        nested = (number(layout["VID"], 1), number(layout["PID"], 1))
        if nested[1] not in (model, pid) or nested[0] != vendor:
            findings.add(f"{label} check embedded layout identity")
            details = f"{label} {key} identifies {nested[0]:04X}:{nested[1]:04X}"
            if size[0] == 1 and size[1] > 1 and not layout.get("LedRegion"):
                details += " without independent LED regions"
            findings.add(details)
        _, edition_key, layout_key = key.split("_")
        if (number(layout["EID"]) not in (0, edition) or int(edition_key) != edition
                or index != int(layout_key)):
            findings.add(f"{label} check edition or layout aliases")
        # Compare the layout actually requested by the file even if its
        # embedded Layout points to a different region.
        wire = frames.get((model, int(layout_key)))
        if key == f"ledConfig_{edition}_{index}" and index in reduced:
            wire = reduced[index]
        if still := stills.pop((pid, int(layout_key), edition), None):
            require(model == pid and wire is None and (model, int(layout_key)) in previews,
                    "still requires its own preview-only model")
            driver = doc.get("rzDeviceConfig")
            if pid in (0x0046, 0x0C00):
                expected = ("rzDevice25Legacy", 0)
            elif pid in (0x0050, 0x0053):
                expected = ("rzDevice25LegacyNoBrightness", 0)
            else:
                expected = ("rzDevice25LedMatrix", 2)
            if (not isinstance(driver, dict)
                    or (driver.get("rzDeviceName"), driver.get("claimInterface")) != expected
                    or doc.get("sendLightingFrameToStorage") is not False):
                findings.add(f"{label} {key} recheck the Studio still command")
            wire = still
        if wire and wire[0] != size:
            findings.add(f"{label} {key} check frame dimensions against active LEDs")
        skip = ()
        if (wire and pid == model and (pid, edition) in JIS_ENTER
                and key == f"ledConfig_{edition}_12"):
            if joined_enter(doc, pid, edition, layout):
                skip = (((2, 14), (3, 14)),)
            else:
                findings.add(f"{label} {key} check the shared Enter key")
        if model == 0x02F4:
            if pid == 0x02F6:
                # There is no BLE frame route. Still flag duplicate LEDs.
                wire = None
            else:
                skip = mini_omissions(doc, pid, edition, int(layout_key), layout)
                if not wire or not skip:
                    findings.add(f"{label} {key} check the Reclusa Mini selection and connection")
        light_positions(layout, size, wire, f"{label} {key}", findings, skip)
        if model == 0x030A and not board_headers(layout):
            findings.add(f"{label} {key} check mainboard ARGB header order")
        preview = previews.get((model, int(layout_key)))
        if (preview is not None and (not independent or independent[0] != int(layout_key))
                and preview_cells(layout) != preview):
            findings.add(f"{label} {key} check preview cells, regions and key assignments")
        record[key] = digest(layout)
    return record


def scan(root, devices=DEVICES):
    root = root.resolve(strict=True)
    catalog, frames, previews = inventory(devices)
    stills = still_inventory(devices)
    models, owners = dashboard(root)
    findings, guides, records = set(), defaultdict(set), {}
    for pid, parents in owners.items():
        model, variant = catalog.get(pid, (None, None))
        if (len(parents) == 1 and model not in parents) or (len(parents) > 1 and variant != "Shared"):
            names = ", ".join(f"{x:04X}" for x in sorted(parents))
            findings.add(f"{pid:04X} check catalog ownership for {names}")
    for model, ids in sorted(models.items()):
        label = f"{model:04X}"
        records[label] = {"connections": {pid: sorted(roles) for pid, roles in ids.items()}}
        doc = load(root, f"products/{model}/mw/manifest.json")
        editions = [0]
        if doc is None:
            findings.add(f"{label} no middleware file in capture")
        else:
            editions, details = middleware(doc, model, guides)
            records[label].update(details)
        for pid in sorted(ids):
            for ed in editions:
                layout = lighting(root, model, pid, ed, frames, previews, stills, findings)
                if layout is not None:
                    records[f"{label}/{pid:04X}.{ed}"] = layout
    for pid, layout, edition in stills:
        findings.add(f"{pid:04X}.{edition} missing Studio still layout {layout}")
    for models_with_guide in guides.values():
        if len(models_with_guide) > 1:
            names = ", ".join(f"{x:04X}" for x in sorted(models_with_guide))
            findings.add(f"Shared firmware guide for {names}")
    return records, sorted(findings), (len(models), len(owners), len(records) - len(models))


def changes(before, after):
    for key in sorted(before.keys() | after.keys()):
        if key not in before:
            yield f"+ {key}"
        elif key not in after:
            yield f"- {key}"
        else:
            old, new = before[key], after[key]
            changed = [k for k in sorted(old.keys() | new.keys()) if old.get(k) != new.get(k)]
            if changed:
                yield f"~ {key} " + ", ".join(changed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("--baseline", type=Path)
    args = parser.parse_args()
    try:
        records, findings, counts = scan(args.capture)
        previous = scan(args.baseline)[0] if args.baseline else None
    except (ValueError, OSError, RecursionError, KeyError, TypeError, AttributeError) as e:
        parser.error(f"cannot read capture ({e})")
    print("{} models, {} connection IDs, {} lighting records".format(*counts))
    for finding in findings:
        print(f"? {finding}")
    if previous is not None:
        for change in changes(previous, records):
            print(change)


if __name__ == "__main__":
    main()
