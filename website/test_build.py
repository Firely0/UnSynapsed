"""Offline catalog compatibility tests. Run python -m unittest website.test_build."""
import json
from pathlib import Path
import tempfile
import unittest

from website import build


class SnapTapTests(unittest.TestCase):
    def test_backend_labels_preserve_hardware_access(self):
        old = ["Lighting", "Snap Tap"]
        self.assertEqual(build.snap_tap(old, "controls"), (old, "controls"))
        self.assertEqual(build.snap_tap(old, "controls", None), (["Lighting"], "controls"))
        self.assertEqual(build.snap_tap(old, "controls", "firmware"),
                         (["Lighting", "Snap Tap (on device)"], "controls"))
        for access, expected in [("id", "local"), ("read", "read"), ("controls", "controls")]:
            labels, result = build.snap_tap(old, access, "software")
            self.assertEqual(labels, ["Lighting", "Snap Tap (linked game, Linux requires X11)"])
            self.assertEqual(result, expected)
        with self.assertRaises(ValueError):
            build.snap_tap(old, "controls", "unknown")

    def legacy(self, **extra):
        records = [
            ["0113", "0113", "Other", "Keypad", "Orbweaver"],
            ["0205", "0205", "Other", "Laptop", "Blade Stealth"],
            ["010D", "010D", "Other", "Keyboard", "BlackWidow"],
            ["0013", "0013", "Other", "Mouse", "Orochi"],
            ["FFFF", "FFFF", "Shared", "Keyboard", "Ambiguous"],
        ]
        with tempfile.TemporaryDirectory() as temp:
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
            self.assertEqual(current[pid]["features"], ["Snap Tap (linked game, Linux requires X11)"])
        self.assertEqual(current["010D"]["access"], "controls")
        self.assertEqual(current["010D"]["features"][0], "Lighting")
        for pid in ["0013", "FFFF"]:
            self.assertEqual(current[pid], old[pid])
        for invalid in ["0113", None, ["FFFF"], ["0013"], ["0000"],
                        ["0113", "0113"], [None], [{}]]:
            with self.assertRaises(ValueError):
                self.legacy(legacy_software_snap_tap=invalid)
