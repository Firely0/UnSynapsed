"""Build the static device catalog from signed, native release inventories."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys

HERE = Path(__file__).resolve().parent
SYSTEMS = ("windows", "macos", "linux")
UNREPORTED = object()
LOCAL_INPUTS = {
    "pod-gesture": "pod gestures", "mouse-side-button": "side buttons",
    "cooling-button": "cooling pad buttons", "wheel": "wheel", "special": "special keys",
    "stick-4": "4-way thumbstick", "stick-8": "8-way thumbstick",
    "keypad-wheel": "keypad wheel", "keypad-button": "keypad buttons",
}


def pictures(repo, site):
    data = (repo / "assets/devices/products.art").read_bytes()
    if data[:8] != b"ORART001":
        raise ValueError("Unknown artwork format")
    folder = site / "images"
    folder.mkdir(exist_ok=True)
    pos, seen = 8, set()
    while pos < len(data):
        model, n = struct.unpack_from("<HI", data, pos)
        key = f"{model:04X}"
        pos += 6
        body = data[pos:pos + n]
        if key in seen or n != len(body) or not body.startswith(b"\x89PNG\r\n\x1a\n"):
            raise ValueError(f"Invalid artwork record {key}")
        (folder / f"{key}.png").write_bytes(body)
        pos += n
        seen.add(key)
    return seen


def transport(c):
    address = c["connection"]
    if address.startswith("Bluetooth"):
        return "Bluetooth"
    if c["wifi"] or c["hue_bridge"]:
        return "Wi-Fi" if c["wifi"] else "Local network"
    # Older signed inventories printed a USB address for Raptor EDID codes.
    if address.startswith("Display") or c["transport"] == "Monitor":
        return "Display"
    if address.startswith("Catalog"):
        return "Unknown"
    return {"Receiver": "Receiver", "Main": "USB", "PS": "PlayStation",
            "Xbox": "Xbox", "USB": "USB"}[c["transport"]]


def usb_alias(c, kind):
    """Return a searchable USB address when the default transport label hides it."""
    if c["transport"] == "Monitor":
        return None  # EDID codes, even in inventories that used to print USB.
    canonical = "1532:" + c["pid"]
    if kind == "Display" and c["transport"] == "Main" and c["connection"].endswith(canonical):
        return canonical
    usb = re.match(r"USB ([0-9A-F]{4}:[0-9A-F]{4})", c["connection"])
    if usb and usb[1] != canonical:
        return usb[1]
    return None


def pairing_features(c):
    if not c["pairing_receiver"]:
        return []
    if c.get("pairing_by_firmware") and c.get("mouse_pairing") and c.get("keyboard_pairing"):
        return ["Mouse or keyboard pairing (firmware dependent)"]
    # Earlier native inventories only identified mouse pairing.
    features = ["Mouse pairing"] if c.get("mouse_pairing", True) else []
    if c.get("keyboard_pairing"):
        features.append("Keyboard pairing")
    return features


def snap_tap(names, access, backend=UNREPORTED):
    # An omitted field belongs to an older inventory. An explicit null
    # means the current release reports no Snap Tap backend for this PID.
    if backend is UNREPORTED:
        return names, access
    names = [label for label in names if label != "Snap Tap"]
    if backend is None:
        return names, access
    if backend == "firmware":
        names.append("Snap Tap (on device)")
    elif backend in ("software", "edit-only"):
        names.append("Snap Tap (linked game)" if backend == "software" else "Snap Tap (editing only)")
        if access == "id":
            access = "local"
    else:
        raise ValueError(f"Unknown Snap Tap backend: {backend}")
    return names, access


def mouse_session(path, platform, record):
    """Separate per-mouse sessions from ordinary desktop triggers."""
    scope = record["mouse_session"]
    buttons = scope["inputs"]
    local = record["desktop_inputs"]
    if (path["kind"] != "USB" or record["connection"] != "USB 1532:" + path["pid"]
            or not buttons or len(set(buttons)) != len(buttons) or not set(buttons) <= set(local)
            or path.get("desktop") != len(local) or type(scope["wayland"]) is not bool
            or type(scope["switch_123"]) is not bool):
        raise ValueError(f"Invalid mouse session for {path['pid']}")
    count = len(buttons)
    path["mouseInputs"] = count
    if "ScrollLeft" in buttons and "ScrollRight" in buttons:
        path["mouseTilt"] = True
    # Older release inventories have only the extra action session.
    # The separate scroll option never makes a dock eligible for a link.
    if "disable_scroll" in scope:
        wheel = scope["disable_scroll"]
        if (not isinstance(wheel, list) or len(wheel) != 2
                or not all(key in wheel and key in buttons for key in ("ScrollUp", "ScrollDown"))
                or count != len(local) or not scope["wayland"]):
            raise ValueError(f"Invalid scroll directions for {path['pid']}")
        path["disableScroll"] = True
    if scope["switch_123"]:
        path["switch123"] = True
    if count == len(local):
        del path["desktop"]
        path["features"] = [s for s in path["features"] if s not in ("Local button playback", "Local macros")]
    else:
        path["desktop"] -= count
    if platform == "windows":
        label = "Extra button actions and macros"
    elif platform == "linux" and scope["wayland"]:
        if record.get("wayland_usb_game_input") is not True:
            raise ValueError(f"Missing Wayland mouse route for {path['pid']}")
        path["mouseWayland"] = True
        label = "Button remapping and macros on Wayland"
    else:
        label = "Extra button actions, editing only" if path.get("disableScroll") else "Offline button editing only"
    path["features"].append(f"{label} ({count})")
    if path.get("disableScroll"):
        path["features"].append("Disable scroll up or down in one app")


def game_input(path, platform, record, software_pair):
    if record and "mouse_session" in record:
        mouse_session(path, platform, record)
        if not path.get("desktop"):
            return
    # The Linux release inventory (including older X11-only releases)
    # determines the extra setup note.
    if platform != "linux":
        return
    # Modern profiles can link assignments on devices that have their own
    # onboard editor. They need neither a desktop-only layout nor Snap Tap.
    if record and record.get("wayland_bluetooth_game_input") is True:
        if (record["connection"] != "Bluetooth " + path["pid"] or record["transport"] != "BLE"
                or record.get("wayland_usb_game_input")):
            raise ValueError(f"Invalid Wayland Bluetooth connection for {path['pid']}")
        path["gameInput"] = "bluetooth-or-x11"
    elif record and record.get("wayland_usb_game_input") is True:
        if record["connection"] != "USB 1532:" + path["pid"] or record["transport"] == "Shared":
            raise ValueError(f"Invalid Wayland input connection for {path['pid']}")
        path["gameInput"] = "usb-or-x11"
    elif software_pair or path.get("desktop") or (record or {}).get("assignment_support", {}).get("linked"):
        path["gameInput"] = "x11"


def dimming_label(connection):
    """Qualify experimental controls without guessing from product names or PIDs."""
    setting = connection.get("experimental_smart_dimming")
    if setting is None:
        return "Smart Dimming"
    if setting["route"] == "usb-configuration":
        return "Smart Dimming (experimental USB setup, no visible dimming observed over USB)"
    if setting["route"] == "dock":
        return f"Smart Dimming (experimental, {setting['name']} {setting['receiver']} only)"
    raise ValueError("Unknown experimental Smart Dimming route")


def media_features(names, c):
    if c.get("chroma_game_candidate"):
        names.append("Chroma game lighting (requires live zones)")
    if c.get("chroma_link_stream"):
        names.append("Chroma Link during a manually started stream")
    for field, via in (("pipewire_app_audio", "PipeWire"),
                       ("installed_cable_app_audio", "requires a virtual audio cable")):
        audio = c.get(field, [])
        if "playback" in audio:
            names.append(f"Playback effects for apps ({via})")
        if "microphone" in audio:
            names.append(f"Mic effects for apps ({via})")


def assignment_features(c, names, access):
    """Use the released editor's eligibility checks. One input may have several routes."""
    counts = c.get("assignment_support")
    if counts is None:
        return access
    keys = {"inputs", "device", "local", "linked", "offline"}
    if (set(counts) != keys or any(type(n) is not int or n < 0 for n in counts.values())
            or not counts["inputs"] or counts["inputs"] > c["editable_inputs"]
            or sum(counts[k] for k in keys - {"inputs"}) < counts["inputs"]
            or max(counts["device"], counts["linked"], counts["local"])
            + counts["offline"] > counts["inputs"]
            or (counts["device"] and not c["writable"])):
        raise ValueError(f"Conflicting assignment routes for {c['pid']}")
    for key, label in (("device", "On-device mapping"), ("local", "Local playback"),
                       ("linked", "Linked Games"), ("offline", "Offline editing only")):
        if counts[key]:
            names.append(f"{label} ({counts[key]})")
    return "local" if access == "id" else access


def route(c, model, notes):
    kind = transport(c)
    pid = c["pid"]
    ob = model["onboard"]
    profile = c["profile_route"]
    onboard = profile not in ("none", "ble-selection") and not c["requires_paired_id"]
    ready = c["writable"] or bool(c["separate_actions"])
    if ready:
        access = "controls"
    elif c["hardware"]:
        access = "read"
    elif c["reports"] == "Local assignments only":
        access = "local"
    else:
        access = "id"
    names = list(c["controls"])
    if c.get("input_test"):
        names.append("Optional input test (read only)")
        if access == "id":
            access = "read"
    # Dedicated editors expose no individual generic controls in --audit-catalog.
    if c["dedicated"]:
        if c["requires_paired_id"]:
            names = ["Dock lighting", "Brightness", "Pairing status"]
        else:
            names = ["Button assignments", "DPI", "DPI stages", "Independent X/Y", "Polling",
                     "Smart polling", "Scroll modes", "Smart-Reel", "Scroll acceleration",
                     "Smart Tracking", "Asymmetric cut-off", "Brightness", "Lighting effects",
                     "Smart Dimming", "Sleep after inactivity", "Low battery threshold",
                     "Battery (read only)", "HyperShift"]
    names.extend(pairing_features(c))
    if c["wifi"]:
        names.append("Wi-Fi lighting")
    if c["hue_bridge"]:
        names += ["Light selection", "Power", "Brightness on dimmable lights"]
    if profile == "ble-selection":
        # A writable lighting preset says nothing about slot selection.
        selection = ready and ob["slots"] > 1
        names.append("Profile switching" if selection else "Profile inventory (read only)")
    if c["naga_v2_wheel"]:
        names.append("Scroll wheel settings")
    if c["automatic_polling"] and c["polling_rates"] and not c["requires_paired_id"]:
        names.append("Smart polling")
    if ready and (c.get("profile_restore") or c.get("device_restore") or c.get("headset_restore")):
        if c.get("profile_restore"):
            names.append("Restore profile settings on reconnect")
        if c.get("device_restore"):
            names.append("Restore device settings on reconnect")
        if "profile_restore" not in c:
            names.append("Restore headset settings on reconnect")
        if c.get("headset_presence"):
            names.append("Restore on wireless wake")
    media_features(names, c)
    if c["keymap_selection"]:
        names.append("Keymap selection")
    if onboard and ob["slots"]:
        names.append("Onboard profiles")
        if ob["stored_input_ids"]:
            names.append("Button assignments" if model["family"] != "Keyboard" else "Key assignments")
        if ob["paired_dial"]:
            names.append("Command dial presets")
        names.extend(field.split(" / ")[-1] for field in c["onboard_tuning"])
        if ob["stored_macros"]:
            names.append("Onboard macros")
    if c["local_playback"] and "assignment_support" not in c:
        names.append("Local playback")
    access = assignment_features(c, names, access)
    names.extend(c["separate_actions"])
    names, access = snap_tap(names, access, c.get("snap_tap", UNREPORTED))
    if not names and ready:
        raise ValueError(f"Missing control descriptions on {pid}")
    functions = [(dimming_label(c) if name == "Smart Dimming" else name)
                 + (" (read only)" if name in c["read_only"] else "")
                 for name in dict.fromkeys(names)]
    result = dict(pid=pid, kind=kind, access=access, features=functions)
    if c.get("component_ids"):
        result["components"] = c["component_ids"]
    if c["transport"] == "Monitor":
        result["panel"] = c["connection"] if c["connection"].startswith("RZR") else "RZR" + pid
    if c["local_playback"]:
        result["local"] = sorted({LOCAL_INPUTS[t] for t in c["local_playback"].values()})
    if onboard and ob["paired_dial"]:
        result["dial"] = ob["paired_dial"]["presets"]
    if onboard and ob["slots"]:
        result["storage"] = True
    if c["resizable_dpi_stages"] and not c["requires_paired_id"]:
        result["resize"] = True
    if usb := usb_alias(c, kind):
        result["usb"] = usb
    if c["requires_paired_id"]:
        result["paired"] = c["requires_paired_id"]
    if c["dedicated"] and not c["requires_paired_id"]:
        result["zones"] = c["dedicated_lighting_zones"]
    if c["polling_rates"]:
        result["rates"] = c["polling_rates"]
    if c["dpi_limit"]:
        result["dpi"] = c["dpi_limit"]
    if c["windows_filter_inputs"]:
        result["driver"] = True
    if c["acknowledgment_only"]:
        result["ack"] = c["acknowledgment_only"]
    if c["import"]:
        result["imports"] = True
    if pid in notes:
        result["tested"] = notes[pid]
    return result


def extra_route(pid, shared, desc, record):
    features = [] if shared or desc == "Identification only" else desc.split(" · ")
    path = dict(pid=pid, kind="Shared ID" if shared else "USB",
                features=features, access="controls" if features else "id")
    if record is None:
        return path
    if record["reports"] != desc or (record["transport"] == "Shared") != shared:
        raise ValueError(f"Conflicting release details for {pid}")
    if record["transport"] in ("BLE", "Bluetooth") or (
            shared and record["connection"].startswith("Bluetooth ")):
        if record["connection"] != f"Bluetooth {pid}":
            raise ValueError(f"Conflicting Bluetooth address for {pid}")
        path["kind"] = "Bluetooth"
    if shared and (record["input_test"] or record["has_controls"] or record["desktop_inputs"]):
        raise ValueError(f"Ambiguous control route for {pid}")
    if "fixed_children" in record:
        if path["kind"] != "Shared ID" or record["connection"] != f"USB 1532:{pid}":
            raise ValueError(f"Invalid shared receiver {pid}")
        path["children"] = record["fixed_children"]
    if record["input_test"]:
        path.update(access="read", features=["Optional input test (read only)"])
    elif not record["has_controls"]:
        path["access"] = "id"
    elif not shared:
        media_features(features, record)
    if record["desktop_inputs"]:
        path["desktop"] = len(record["desktop_inputs"])
    return path


def load(source, platform, records, art, notes):
    doc = json.loads((source / f"{platform}.json").read_bytes())
    if doc["platform"] != platform or len(doc["models"]) != doc["products"]:
        raise ValueError(f"Wrong or incomplete {platform} catalog")
    models = []
    for item in doc["models"]:
        key, memory = item["model"], item["onboard"]
        paths = []
        for c in item["connections"]:
            path = route(c, item, notes)
            game_input(path, platform, c, c.get("snap_tap") == "software")
            paths.append(path)
        model = dict(id=key, name=" ".join(item["name"].strip("| ").split()), family=item["family"],
                     art=key in art, paths=sorted(paths, key=lambda p: p["pid"] != key))
        for path, c in zip(paths, item["connections"]):
            if "pc_connections" not in c:
                continue
            ids = c["pc_connections"]
            valid = {q["pid"] for q in item["connections"]
                     if q["writable"] and q["pid"] != c["pid"]
                     and q["transport"] in ("Main", "USB", "Receiver")
                     and not q["connection"].startswith("Bluetooth ")}
            if not ids or set(ids) != valid or len(ids) != len(valid):
                raise ValueError(f"Invalid PC connection for {c['pid']}")
            path["pc"] = ids
        if memory["slots"]:
            model["memory"] = dict(slots=memory["slots"], macros=memory["stored_macros"],
                                   switch=memory["hardware_switch"], navigation=memory["navigation"] != "-")
            if memory.get("reported_slots_only"):
                model["memory"]["reportedOnly"] = True
        models.append(model)

    # The dashboard totals exclude legacy and ambiguous IDs. Older
    # releases describe those records only in the CLI listing.
    lines = (source / f"{platform}.txt").read_text(encoding="utf8").splitlines()
    dashboard = {m["id"] for m in models}
    extras = [r for r in records if r[2] in ("Other", "Shared")
              or (r[2] in ("BLE", "Bluetooth") and r[1] not in dashboard)]
    additional = {c["pid"]: c for c in doc.get("additional_connections", [])}
    if "additional_connections" in doc and (len(additional) != len(doc["additional_connections"])
            or set(additional) != {row[0] for row in extras}):
        raise ValueError(f"Additional connection mismatch for {platform}")
    legacy_pairs = doc.get("legacy_software_snap_tap", [])
    legacy_ids = {pid for pid, _, flavor, family, *_ in extras
                  if flavor != "Shared" and family in ("Keyboard", "Keypad", "Laptop")}
    if (not isinstance(legacy_pairs, list)
            or any(not isinstance(pid, str) or pid not in legacy_ids for pid in legacy_pairs)
            or len(set(legacy_pairs)) != len(legacy_pairs)):
        raise ValueError(f"Invalid legacy Snap Tap inventory for {platform}")
    legacy_pairs = set(legacy_pairs)
    for pid, model_id, flavor, family, *_, name in extras:
        # --catalog prints the connection address first and the model ID
        # second. Multiple USB modes can have the same model and name.
        prefix = f"{model_id}  {flavor:10} {family:12} {name:44} "
        record = additional.get(pid)
        if flavor in ("BLE", "Bluetooth") and (not record or record["transport"] != flavor):
            raise ValueError(f"Missing Bluetooth inventory for {pid}")
        if record is not None:
            prefix = f"{record['connection']:26}  {prefix}"
        matches = [line.split(prefix, 1)[1] for line in lines if prefix in line]
        if len(matches) != 1:
            raise ValueError(f"No unique --catalog entry for {pid}")
        desc = re.sub(r" · \d+ inputs$", "", matches[0])
        shared = flavor == "Shared"
        path = extra_route(pid, shared, desc, record)
        if record and record.get("snap_tap") == "edit-only":
            if pid in legacy_pairs or pid not in legacy_ids:
                raise ValueError(f"Conflicting Snap Tap support for {pid}")
            path["features"], path["access"] = snap_tap(path["features"], path["access"], "edit-only")
        if pid in legacy_pairs:
            path["features"], path["access"] = snap_tap(path["features"], path["access"], "software")
        game_input(path, platform, record, pid in legacy_pairs)
        models.append(dict(id=pid, name=name, family=family, art=pid in art,
                           extra="Shared ID" if shared else "Legacy", paths=[path]))
    pids = [p["pid"] for m in models for p in m["paths"]]
    if (len(set(pids)) != len(pids) or sorted(pids) != sorted(r[0] for r in records) or len(lines) != len(pids)
            or not set(notes) <= set(pids)):
        raise ValueError(f"Connection inventory mismatch for {platform}")
    check_components(models, pids)
    link_fixed_receivers(models)
    by_pid = {p["pid"]: m for m in models for p in m["paths"]}
    for model in models:
        for path in model["paths"]:
            if "paired" in path:
                partner = by_pid[path["paired"]]
                path["partner"] = partner["name"]
                partner.setdefault("docks", []).append(dict(
                    name=model["name"], pid=path["pid"], rate=max(path.get("rates") or [0])
                ))
    print(platform,
          doc["products"], "products,", len(extras), "additional IDs,", len(pids), "total connections")
    return models


def link_fixed_receivers(models):
    """Show both child editors. The radio itself has no controls."""
    routes = {p["pid"]: (m, p) for m in models for p in m["paths"]}
    for pid, (_, path) in routes.items():
        if "children" not in path:
            continue
        ids = path["children"]
        if not isinstance(ids, list) or len(ids) != 2:
            raise ValueError(f"Expected a mouse and keyboard for {pid}")
        path["children"] = []
        for family, child in zip(("Mouse", "Keyboard"), ids):
            if not isinstance(child, str) or child not in routes:
                raise ValueError(f"Unknown device for {pid}")
            model, route = routes[child]
            if (model["family"] != family or model["id"] != child or "extra" in model
                    or "fixedReceiver" in route):
                raise ValueError(f"Ambiguous {family} for {pid}")
            path["children"].append(dict(pid=child, name=model["name"]))
            route["fixedReceiver"] = pid


def check_components(models, pids):
    """Search aliases cannot overlap a real connection or another model."""
    seen = set(pids)
    for model in models:
        for path in model["paths"]:
            for pid in path.get("components", []):
                if not re.fullmatch("[0-9A-F]{4}", pid) or pid in seen:
                    raise ValueError(f"Invalid or ambiguous USB component ID {pid}")
                seen.add(pid)


def export(args):
    """Run the release inventory commands only after offline signature verification."""
    platform = {"win32": "windows", "darwin": "macos", "linux": "linux"}[sys.platform]
    binary = args.binary.absolute()
    if not binary.name.lower().startswith(f"unsynapsed-{platform}-"):
        raise ValueError(f"Expected a {platform} executable")
    verify = HERE.parent / "tools/verify-release.py"
    subprocess.run([sys.executable, str(verify), "--version", args.version, str(binary)], check=True)

    def run(flag):
        return subprocess.check_output(
            [str(binary), flag], timeout=90, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)
        )

    audit, listing = run("--audit-catalog"), run("--catalog")
    doc = json.loads(audit)
    if doc["platform"] != platform or not doc["models"] or not listing.strip():
        raise ValueError("Incomplete or incompatible catalog output")
    args.data.mkdir(exist_ok=True, parents=True)
    info = {"version": args.version, "asset": binary.name, "sha256": {}}
    for suffix, data in (("json", audit), ("txt", listing)):
        (args.data / f"{platform}.{suffix}").write_bytes(data)
        info["sha256"][suffix] = hashlib.sha256(data).hexdigest()
    (args.data / f"{platform}.meta.json").write_text(json.dumps(info) + "\n", encoding="utf8")
    print(platform, doc["products"], "products,", len(listing.splitlines()), "connections")


def build(args):
    args.output.mkdir(parents=True, exist_ok=True)
    art = pictures(args.repo, args.output)
    table = (args.repo / "devices/catalog.tsv").read_text(encoding="utf8")
    records = [line.split("\t") for line in table.splitlines() if line and not line.startswith("#")]
    notes = json.loads((HERE / "checks.json").read_bytes())
    platforms = {}
    for platform in SYSTEMS:
        info = json.loads((args.data / f"{platform}.meta.json").read_bytes())
        if info["version"] != args.version or info.get("method") == "source":
            raise ValueError(f"Expected native {platform} inventory for {args.version}")
        for suffix in ("json", "txt"):
            raw = (args.data / f"{platform}.{suffix}").read_bytes()
            if hashlib.sha256(raw).hexdigest() != info["sha256"][suffix]:
                raise ValueError(f"Re-export the changed {platform} catalog")
        platforms[platform] = load(args.data, platform, records, art, notes.get(platform, {}))
    data = json.dumps(dict(version=args.version, systems=platforms), separators=(",", ":"), ensure_ascii=False)
    (args.output / "catalog.js").write_text("const catalog = " + data + ";\n", encoding="utf8")
    for page in ["index.html", "style.css", "app.js"]:
        shutil.copyfile(HERE / page, args.output / page)
    shutil.copyfile(args.repo / "assets/sidewinder.svg", args.output / "logo.svg")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--data", type=Path, required=True)
    jobs = parser.add_subparsers(required=True)
    native = jobs.add_parser("export", help="Export the current system's signed catalog")
    native.add_argument("binary", type=Path)
    native.set_defaults(job=export)
    site = jobs.add_parser("build", help="Combine the native inventories and matching release artwork")
    site.add_argument("--repo", type=Path, required=True)
    site.add_argument("--output", type=Path, required=True)
    site.set_defaults(job=build)
    args = parser.parse_args()
    args.job(args)


if __name__ == "__main__":
    main()
