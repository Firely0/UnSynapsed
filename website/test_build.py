"""Offline catalog compatibility tests. Run python -m unittest website.test_build."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from website import build


class DimmingTests(unittest.TestCase):
    def test_audit_restrictions_do_not_promote_the_whole_receiver(self):
        self.assertEqual(build.dimming_label({}), "Smart Dimming")
        usb = dict(experimental_smart_dimming=dict(route="usb-configuration"))
        self.assertIn("no visible dimming observed over USB", build.dimming_label(usb))
        dock = dict(experimental_smart_dimming=dict(route="dock", receiver="00A4", name="Mouse Dock Pro"))
        self.assertIn("Mouse Dock Pro 00A4 only", build.dimming_label(dock))
        with self.assertRaises(ValueError):
            build.dimming_label(dict(experimental_smart_dimming=dict(route="unknown")))


class SnapTapTests(unittest.TestCase):
    def test_backend_labels_preserve_hardware_access(self):
        old = ["Lighting", "Snap Tap"]
        self.assertEqual(build.snap_tap(old, "controls"), (old, "controls"))
        self.assertEqual(build.snap_tap(old, "controls", None), (["Lighting"], "controls"))
        self.assertEqual(build.snap_tap([], "id", "edit-only"), (["Snap Tap (editing only)"], "local"))
        self.assertEqual(build.snap_tap(old, "controls", "firmware"),
                         (["Lighting", "Snap Tap (on device)"], "controls"))
        for access, expected in [("id", "local"), ("read", "read"), ("controls", "controls")]:
            labels, result = build.snap_tap(old, access, "software")
            self.assertEqual(labels, ["Lighting", "Snap Tap (linked game)"])
            self.assertEqual(result, expected)
        with self.assertRaises(ValueError):
            build.snap_tap(old, "controls", "unknown")

    def test_wayland_requires_the_linux_inventory_and_the_specific_usb_route(self):
        current = dict(connection="USB 1532:0228", transport="Main", wayland_usb_game_input=True)
        for platform in ("windows", "macos", "linux"):
            path = {"pid": "0228"}
            build.game_input(path, platform, current, True)
            self.assertEqual(path.get("gameInput"), "usb-or-x11" if platform == "linux" else None)
        path = {"pid": "0228"}
        build.game_input(path, "linux", None, False)
        self.assertNotIn("gameInput", path)
        for unsupported in (dict(connection="Bluetooth 0228"), dict(transport="Shared"), dict(connection="USB 1532:0001")):
            with self.assertRaises(ValueError):
                build.game_input(path, "linux", current | unsupported, True)
        path["desktop"] = 5
        build.game_input(path, "linux", None, False)
        self.assertEqual(path["gameInput"], "x11")
        build.game_input(path, "linux", current, False)
        self.assertEqual(path["gameInput"], "usb-or-x11")

    def test_onboard_editor_also_supports_linked_assignments_without_a_pair_table(self):
        for pid, transport in (("0099", "Main"), ("00AB", "Receiver")):
            with self.subTest(pid=pid):
                path = {"pid": pid, "access": "controls"}
                record = dict(connection=f"USB 1532:{pid}", transport=transport)
                build.game_input(path, "linux", record, False)
                self.assertNotIn("gameInput", path)
                build.game_input(path, "linux", record | {"wayland_usb_game_input": True}, False)
                self.assertEqual(path["gameInput"], "usb-or-x11")
                self.assertNotIn("desktop", path)
                with self.assertRaises(ValueError):
                    build.game_input(path, "linux", record | {"wayland_usb_game_input": True, "transport": "Shared"}, False)

    def legacy(self, **extra):
        records = [
            ["0113", "0113", "Other", "Keypad", "Orbweaver"],
            ["0205", "0205", "Other", "Laptop", "Blade Stealth"],
            ["010D", "010D", "Other", "Keyboard", "BlackWidow"],
            ["0013", "0013", "Other", "Mouse", "Orochi"],
            ["FFFF", "FFFF", "Shared", "Keyboard", "Ambiguous"],
        ]
        with TemporaryDirectory() as temp:
            source = Path(temp)
            doc = dict(platform="linux", products=0, models=[], **extra)
            (source / "linux.json").write_text(json.dumps(doc), encoding="utf8")
            lines = []
            for pid, _, flavor, family, name in records:
                description = "Lighting" if pid == "010D" else "Identification only"
                lines.append(f"{pid}  {flavor:10} {family:12} {name:44} {description} · 0 inputs")
            (source / "linux.txt").write_text("\n".join(lines), encoding="utf8")
            models = build.load(source, "linux", records, set(), {})
            return {m["id"]: m["paths"][0] for m in models}

    def test_legacy_uses_only_reported_connections(self):
        old = self.legacy()
        current = self.legacy(legacy_software_snap_tap=["0113", "0205", "010D"])
        for pid in ["0113", "0205"]:
            self.assertEqual(old[pid]["features"], [])
            self.assertEqual(old[pid]["access"], "id")
            self.assertEqual(current[pid]["access"], "local")
            self.assertEqual(current[pid]["features"], ["Snap Tap (linked game)"])
        self.assertEqual(current["010D"]["access"], "controls")
        self.assertEqual(current["010D"]["features"][0], "Lighting")
        for pid in ["0013", "FFFF"]:
            self.assertEqual(current[pid], old[pid])
        for invalid in ["0113", None, ["FFFF"], ["0013"], ["0000"],
                        ["0113", "0113"], [None], [{}]]:
            with self.assertRaises(ValueError):
                self.legacy(legacy_software_snap_tap=invalid)

    def test_connection_assignment_counts_never_give_an_offline_layout_device_access(self):
        c = dict(pid="0A72", editable_inputs=7, writable=False)
        names = []
        self.assertEqual(build.assignment_features(c, names, "id"), "id")
        counts = dict(inputs=7, device=0, local=0, linked=0, offline=7)
        c["assignment_support"] = counts
        self.assertEqual(build.assignment_features(c, names, "id"), "local")
        self.assertEqual(names, ["Offline editing only (7)"])
        for bad in (dict(device=7, offline=0), dict(local=7), dict(offline=8)):
            with self.assertRaises(ValueError):
                build.assignment_features(c | dict(assignment_support=counts | bad), [], "id")

    def test_bluetooth_lighting_alone_never_promises_slot_switching_or_uploads(self):
        c = dict(pid="02F6", connection="Bluetooth 02F6", transport="BLE", writable=True,
                 wifi=False, hue_bridge=False, profile_route="ble-selection", requires_paired_id=None,
                 controls=["Backlight effect"], read_only=[], separate_actions=[], dedicated=False,
                 pairing_receiver=False, naga_v2_wheel=False, automatic_polling=False,
                 keymap_selection=False, local_playback={}, resizable_dpi_stages=False,
                 polling_rates=[], dpi_limit=None, windows_filter_inputs=[], acknowledgment_only=[])
        c["import"] = False
        for slots in (1, 5):
            route = build.route(c, {"onboard": {"slots": slots}}, {})
            self.assertIn("Backlight effect", route["features"])
            self.assertEqual("Profile switching" in route["features"], slots > 1)
            self.assertEqual("Profile inventory (read only)" in route["features"], slots == 1)
            self.assertNotIn("storage", route)

    def test_shared_bluetooth_address_is_never_a_usb_control(self):
        desc = "Identification only"
        record = dict(transport="Shared", connection="Bluetooth 0A65", reports=desc,
                      input_test=False, has_controls=False, desktop_inputs=[])
        self.assertEqual(build.extra_route("0A65", True, desc, record),
                         dict(kind="Bluetooth", pid="0A65", features=[], access="id"))
        with self.assertRaises(ValueError):
            build.extra_route("0A66", True, desc, record)
        with self.assertRaises(ValueError):
            build.extra_route("0A65", True, desc, record | dict(has_controls=True))

    def test_fixed_receiver_links_to_both_editors_without_claiming_controls(self):
        record = dict(transport="Shared", connection="USB 1532:0904", reports="Identification only",
                      input_test=False, has_controls=False, desktop_inputs=[], fixed_children=["0075", "023E"])

        def kit(ids):
            route = build.extra_route("0904", True, record["reports"], record | dict(fixed_children=ids))
            models = [dict(id=i, name=f, family=f, paths=[dict(pid=i)]) for i, f in
                      [("0075", "Mouse"), ("023E", "Keyboard")]]
            build.link_fixed_receivers(models + [dict(paths=[route])])
            return route, models

        receiver, models = kit(record["fixed_children"])
        self.assertEqual(receiver["access"], "id")
        self.assertEqual([c["pid"] for c in receiver["children"]], ["0075", "023E"])
        for model in models:
            self.assertEqual(model["paths"][0]["fixedReceiver"], "0904")
        for bad in [[], ["023E", "0075"], ["0075", "0075"], ["0075", "9999"]]:
            with self.assertRaises(ValueError):
                kit(bad)
        with self.assertRaises(ValueError):
            build.extra_route("0A65", True, record["reports"], record | dict(connection="Bluetooth 0A65"))

    def test_legacy_bluetooth_keeps_its_transport_and_software_only_access(self):
        records = [["0206", "0206", "BLE", "Keyboard", "Turret Keyboard"],
                   ["0014", "0013", "Bluetooth", "Mouse", "Orochi 2011"]]
        desc = "Identification only"
        doc = dict(platform="linux", products=0, models=[], legacy_software_snap_tap=["0206"],
                   additional_connections=[])
        lines = []
        for pid, model, flavor, family, name in records:
            address = f"Bluetooth {pid}"
            doc["additional_connections"].append(dict(
                pid=pid, connection=address, reports=desc, transport=flavor,
                has_controls=False, desktop_inputs=[], input_test=False))
            lines.append(f"{address:26}  {model}  {flavor:10} {family:12} {name:44} {desc} · 0 inputs")
        with TemporaryDirectory() as temp:
            source = Path(temp)
            (source / "linux.json").write_text(json.dumps(doc), encoding="utf8")
            (source / "linux.txt").write_text("\n".join(lines), encoding="utf8")
            keyboard, mouse = build.load(source, "linux", records, set(), {})
            for device in [keyboard, mouse]:
                self.assertEqual(device["paths"][0]["kind"], "Bluetooth")
            self.assertEqual(keyboard["paths"][0]["access"], "local")
            self.assertEqual(mouse["paths"][0]["access"], "id")
            doc["additional_connections"][0]["connection"] = "USB 1532:0206"
            (source / "linux.json").write_text(json.dumps(doc), encoding="utf8")
            with self.assertRaisesRegex(ValueError, "Bluetooth|unique"):
                build.load(source, "linux", records, set(), {})

    def test_structured_legacy_inventory_keeps_snap_tap_and_input_access(self):
        rows = [
            ["0113", "0113", "Other", "Keypad", "Orbweaver"],
            ["010D", "010D", "Other", "Keyboard", "BlackWidow"],
            ["0900", "0900", "Other", "Gamepad", "Controller"],
        ]
        records, listing = [], []
        for pid, model, flavor, family, name in rows:
            address = "USB 1532:" + pid
            desc = {"0113": "Identification only", "010D": "Local assignments only",
                    "0900": "USB ID · Optional input test"}[pid]
            local = ["KEY_A"] if pid == "010D" else []
            records.append(dict(pid=pid, transport=flavor, connection=address,
                                reports=desc, input_test=pid == "0900",
                                has_controls=bool(local), desktop_inputs=local))
            listing.append(f"{address:26}  {model}  {flavor:10} {family:12} {name:44} {desc} · {len(local)} inputs")
        records[0]["wayland_usb_game_input"] = True
        doc = dict(platform="linux", products=0, models=[],
                   additional_connections=records,
                   legacy_software_snap_tap=["0113", "010D"])
        with TemporaryDirectory() as temp:
            source = Path(temp)
            (source / "linux.json").write_text(json.dumps(doc), encoding="utf8")
            (source / "linux.txt").write_text("\n".join(listing), encoding="utf8")
            paths = {m["id"]: m["paths"][0] for m in build.load(source, "linux", rows, set(), {})}
        self.assertEqual(paths["0113"]["access"], "local")
        self.assertEqual(paths["010D"]["access"], "controls")
        self.assertEqual(paths["010D"]["desktop"], 1)
        self.assertEqual(paths["0113"]["gameInput"], "usb-or-x11")
        self.assertEqual(paths["010D"]["gameInput"], "x11")
        self.assertNotIn("gameInput", paths["0900"])
        for pid in ["0113", "010D"]:
            self.assertIn("Snap Tap (linked game)", paths[pid]["features"])
        self.assertEqual(paths["0900"]["access"], "read")
        self.assertEqual(paths["0900"]["features"], ["Optional input test (read only)"])


class DisplayTests(unittest.TestCase):
    def test_wayland_bluetooth_is_explicit_and_connection_specific(self):
        current = dict(connection="Bluetooth 02D6", transport="BLE", wayland_bluetooth_game_input=True)
        for platform in build.SYSTEMS:
            path = dict(pid="02D6")
            build.game_input(path, platform, current, True)
            self.assertEqual(path.get("gameInput"), "bluetooth-or-x11" if platform == "linux" else None)
        for wrong in [dict(connection="Bluetooth 02D7"), dict(transport="Shared"),
                      dict(wayland_usb_game_input=True)]:
            with self.assertRaises(ValueError):
                build.game_input(dict(pid="02D6"), "linux", current | wrong, True)
        # A previous release inventory can have the Bluetooth connection but no evdev route.
        path = dict(pid="02D6")
        build.game_input(path, "linux", dict(connection="Bluetooth 02D6", transport="BLE"), True)
        self.assertEqual(path["gameInput"], "x11")

    def test_docked_mouse_buttons_do_not_advertise_global_desktop_playback(self):
        desc = "Polling · Local button playback · Local macros"
        dock = dict(connection="USB 1532:003F", reports=desc, transport="Other",
                    desktop_inputs=["RightClick", "1"], has_controls=True, input_test=False,
                    mouse_session=dict(inputs=["RightClick", "1"], wayland=True, switch_123=False))
        for platform, label in [("windows", "Extra button actions and macros (2)"),
                                ("linux", "Button remapping and macros on Wayland (2)"),
                                ("macos", "Offline button editing only (2)")]:
            path = build.extra_route("003F", False, desc, dock)
            build.game_input(path, platform, dock | dict(wayland_usb_game_input=platform == "linux"), False)
            self.assertEqual(path["features"], ["Polling", label])
            self.assertEqual(path["mouseInputs"], 2)
            self.assertNotIn("desktop", path)
            self.assertNotIn("gameInput", path)
            self.assertNotIn("disableScroll", path)
        for bad in [[], ["1", "1"], ["2"]]:
            with self.assertRaises(ValueError):
                build.game_input(build.extra_route("003F", False, desc, dock), "windows",
                                 dock | dict(mouse_session=dock["mouse_session"] | dict(inputs=bad)), False)
        with self.assertRaises(ValueError):
            build.game_input(build.extra_route("003F", False, desc, dock), "linux", dock, False)

    def test_dock_scroll_disable_is_separate_from_extra_actions_and_links(self):
        desc = "Polling · Local button playback · Local macros"
        wheel = ["ScrollUp", "ScrollDown"]
        inputs = ["RightClick"] + wheel
        scope = dict(inputs=inputs, wayland=True, switch_123=False, disable_scroll=wheel)
        dock = dict(connection="USB 1532:003F", reports=desc, transport="Other",
                    desktop_inputs=inputs, has_controls=True, input_test=False,
                    mouse_session=scope, wayland_usb_game_input=True)
        for platform in build.SYSTEMS:
            path = build.extra_route("003F", False, desc, dock)
            build.game_input(path, platform, dock, False)
            self.assertTrue(path["disableScroll"])
            self.assertIn("Disable scroll up or down in one app", path["features"])
            self.assertNotIn("Local button playback", path["features"])
            self.assertNotIn("desktop", path)
            self.assertNotIn("gameInput", path)
            if platform == "macos":
                self.assertIn("Extra button actions, editing only (3)", path["features"])
        for bad in [None, [], ["ScrollUp"], ["ScrollUp", "ScrollUp"], ["ScrollDown", "RightClick"],
                    ["ScrollUp", {}]]:
            with self.assertRaises(ValueError):
                build.game_input(build.extra_route("003F", False, desc, dock), "windows",
                                 dock | dict(mouse_session=scope | dict(disable_scroll=bad)), False)
        for invalid in [dict(inputs=["RightClick", "ScrollUp"]), dict(wayland=False)]:
            with self.assertRaises(ValueError):
                build.game_input(build.extra_route("003F", False, desc, dock), "windows",
                                 dock | dict(mouse_session=scope | invalid), False)

    def test_wheel_tilt_follows_the_session_inputs_in_each_inventory(self):
        desc = "Polling · Local button playback · Local macros"
        for platform in ("windows", "linux", "macos"):
            for inputs in (["KEY_1"], ["ScrollLeft", "ScrollRight"],
                           ["KEY_1", "ScrollLeft", "ScrollRight"]):
                session = dict(inputs=inputs, wayland=True, switch_123=False)
                mouse = dict(connection="USB 1532:003E", reports=desc, transport="Other",
                             desktop_inputs=["RightClick", *inputs], mouse_session=session,
                             input_test=False, has_controls=True, wayland_usb_game_input=True)
                path = build.extra_route("003E", False, desc, mouse)
                build.game_input(path, platform, mouse, False)
                self.assertEqual(path["desktop"], 1)
                self.assertEqual(path["mouseInputs"], len(inputs))
                self.assertEqual(path.get("mouseTilt", False), "ScrollLeft" in inputs)
                self.assertNotIn("disableScroll", path)

    def test_wired_pointer_and_windows_only_thumb_bindings_remain_separate(self):
        desc = "Polling · Local button playback · Local macros"
        mouse = dict(connection="USB 1532:0036", reports=desc, transport="Other",
                     desktop_inputs=["RightClick", "1"], has_controls=True, input_test=False,
                     mouse_session=dict(inputs=["1"], wayland=False, switch_123=True),
                     wayland_usb_game_input=True)
        path = build.extra_route("0036", False, desc, mouse)
        build.game_input(path, "linux", mouse, False)
        self.assertEqual(path["desktop"], 1)
        self.assertEqual(path["mouseInputs"], 1)
        self.assertTrue(path["switch123"])
        self.assertNotIn("mouseWayland", path)
        self.assertIn("Offline button editing only (1)", path["features"])
        self.assertEqual(path["gameInput"], "usb-or-x11")

    def test_cable_audio_requires_the_reported_direction(self):
        names = []
        build.media_features(names, dict(installed_cable_app_audio=["microphone"]))
        self.assertEqual(names, ["Mic effects for apps (requires a virtual audio cable)"])
        build.media_features(names, dict(installed_cable_app_audio=["playback"]))
        self.assertEqual(names[-1], "Playback effects for apps (requires a virtual audio cable)")

    def test_keyboard_pairing_requires_an_explicit_receiver_capability(self):
        receiver = dict(pairing_receiver=True)
        self.assertEqual(build.pairing_features(receiver), ["Mouse pairing"])
        self.assertEqual(build.pairing_features(dict(receiver, pairing_by_firmware=True,
                                                     mouse_pairing=True, keyboard_pairing=True)),
                         ["Mouse or keyboard pairing (firmware dependent)"])
        self.assertEqual(build.pairing_features(dict(receiver, keyboard_pairing=False)),
                         ["Mouse pairing"])
        self.assertEqual(build.pairing_features(dict(receiver, keyboard_pairing=True)),
                         ["Mouse pairing", "Keyboard pairing"])
        self.assertEqual(build.pairing_features(dict(pairing_receiver=False, keyboard_pairing=True)), [])
        self.assertEqual(build.pairing_features(dict(receiver, mouse_pairing=False, keyboard_pairing=True)),
                         ["Keyboard pairing"])
        self.assertEqual(build.pairing_features(dict(receiver, mouse_pairing=False)), [])

    def test_display_stands_retain_the_usb_address_from_the_native_audit(self):
        for pid in ["0F12", "0F28"]:
            connection = dict(pid=pid, transport="Main", wifi=False, hue_bridge=False,
                              connection=f"Display · DDC/CI and USB lighting: 1532:{pid}")
            kind = build.transport(connection)
            self.assertEqual(kind, "Display")
            self.assertEqual(build.usb_alias(connection, kind), "1532:" + pid)

    def test_raptor_input_ids_are_never_usb_routes(self):
        for address in ["RZR1402 · USB-C", "USB 1532:1402"]:
            connection = dict(pid="1402", connection=address, transport="Monitor",
                              wifi=False, hue_bridge=False)
            self.assertEqual(build.transport(connection), "Display")
            self.assertIsNone(build.usb_alias(connection, "Display"))
        self.assertEqual(build.transport(dict(connection="USB 1532:0F12", transport="Main",
                                              wifi=False, hue_bridge=False)), "USB")
        self.assertEqual(build.usb_alias(dict(pid="030A", transport="Main",
                                             connection="USB 26CE:01A2"), "USB"), "26CE:01A2")

    def test_components_cannot_claim_a_connection_or_another_product(self):
        for ids in [["0D03"], ["0D01", "0D01"], ["0d01"], ["1532:0D02"]]:
            with self.subTest(ids=ids), self.assertRaises(ValueError):
                build.check_components([dict(paths=[dict(components=ids)])], ["0D03"])
        build.check_components([dict(paths=[dict(components=["0D01", "0D02"])])], ["0D03"])

    def test_input_tests_are_separate_from_desktop_mappings(self):
        test = "USB ID · Optional input test"
        console = dict(pid="0A72", connection="USB 1532:0A72", transport="Xbox",
                       wifi=False, hue_bridge=False, profile_route="none", controls=[],
                       read_only=[], writable=False, hardware=False, separate_actions=[],
                       reports=test, dedicated=False, pairing_receiver=False, naga_v2_wheel=False,
                       automatic_polling=False, keymap_selection=False, local_playback={},
                       resizable_dpi_stages=False, requires_paired_id=None, polling_rates=[],
                       dpi_limit=None, windows_filter_inputs=[], acknowledgment_only=[])
        console["import"] = False
        model = dict(onboard=dict(slots=0))
        for flag in [True, False]:
            path = build.route(console | dict(input_test=flag), model, {})
            self.assertEqual(path["access"], "read" if flag else "id")
            self.assertEqual(path["features"], ["Optional input test (read only)"] if flag else [])
        pad = dict(transport="Other", reports=test, input_test=True,
                   has_controls=False, desktop_inputs=[])
        self.assertEqual(build.extra_route("0900", False, test, pad)["access"], "read")
        with self.assertRaises(ValueError):
            build.extra_route("0900", False, "Identification only", pad)
        desc = "Local assignments only"
        board = dict(transport="Other", reports=desc, input_test=False,
                     has_controls=True, desktop_inputs=["KEY_W", "KEY_F1"])
        path = build.extra_route("011E", False, desc, board)
        self.assertEqual((path["access"], path["desktop"]), ("controls", 2))
        self.assertEqual(build.extra_route("011E", False, desc, None)["features"], [desc])

    def test_legacy_lighting_requires_a_reported_route(self):
        desc = "Headset effect · System audio"
        board = dict(transport="Other", reports=desc, has_controls=True,
                     input_test=False, desktop_inputs=[])
        def features():
            return build.extra_route("0504", False, desc, board)["features"]

        self.assertEqual(features(), desc.split(" · "))
        board["chroma_game_candidate"] = True
        self.assertIn("Chroma game lighting (requires live zones)", features())
        board["chroma_game_candidate"] = False
        self.assertEqual(features(), desc.split(" · "))
        board["chroma_link_stream"] = True
        self.assertIn("Chroma Link during a manually started stream", features())
        self.assertNotIn("Chroma game lighting (requires live zones)", features())
        board.update(chroma_game_candidate=True, has_controls=False, input_test=True)
        self.assertEqual(features(), ["Optional input test (read only)"])

    def test_legacy_mode_ids_share_a_model_without_sharing_an_input_test(self):
        name = "Wolverine V2 Pro"
        rows, lines, records = [], [], []
        for pid, test in [("100B", True), ("1010", False)]:
            rows.append([pid, "100B", "Other", "Gamepad", name])
            connection = "USB 1532:" + pid
            desc = "USB ID · Optional input test" if test else "Identification only"
            lines.append(f"{connection:26}  100B  {'Other':10} {'Gamepad':12} {name:44} {desc} · 0 inputs")
            records.append(dict(pid=pid, transport="Other", connection=connection, reports=desc,
                                input_test=test, has_controls=False, desktop_inputs=[]))
        doc = dict(platform="windows", products=0, models=[], additional_connections=records)
        with TemporaryDirectory() as tmp:
            source = Path(tmp)
            (source / "windows.json").write_text(json.dumps(doc), encoding="utf8")
            listing = source / "windows.txt"
            listing.write_text("\n".join(lines), encoding="utf8")
            models = build.load(source, "windows", rows, set(), {})
            self.assertEqual([(m["id"], m["paths"][0]["access"]) for m in models],
                             [("100B", "read"), ("1010", "id")])
            listing.write_text("\n".join(lines).replace("1532:1010", "1532:100B"), encoding="utf8")
            with self.assertRaises(ValueError):
                build.load(source, "windows", rows, set(), {})

            # Earlier releases have no structured records for legacy IDs.
            del doc["additional_connections"]
            (source / "windows.json").write_text(json.dumps(doc), encoding="utf8")
            listing.write_text(lines[0], encoding="utf8")
            self.assertEqual(build.load(source, "windows", rows[:1], set(), {})[0]["id"], "100B")
