"""Run with python -IB -m unittest discover -s tools."""

import json
import tempfile
import unittest
from pathlib import Path

from check_manifests import board_headers, changes, scan, settings_only_headset


class ManifestCheck(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "catalog.tsv").write_text(
            "0010\t0010\tMain\n0011\t0011\tMain\n0020\t0020\tShared\n", encoding="utf-8"
        )
        (self.root / "leds.tsv").write_text("0010.1\tframe\t6\t22\n", encoding="utf-8")
        (self.root / "led-stills.tsv").write_text("", encoding="utf-8")
        self.dump("dashboard/AvailableDevices.json", [
            {"productId": 16, "dongleId": [32]}, {"productId": 17, "dongleId": 32},
        ])
        self.guide = {"latestFirmwareInfo": {"guide": "same"}, "editionId": [0, 128]}
        for model in (16, 17):
            self.dump(f"products/{model}/mw/manifest.json", self.guide)
        self.layout = {"VID": 0x1532, "PID": 16, "EID": 128, "Layout": 1,
                       "DeviceMaxRow": 6, "DeviceMaxCol": 22}
        self.doc = {"vendorId": 0x1532, "productId": 16, "ledConfig": {"ledConfig_128_1": self.layout}}
        self.product = "products/16/mw/lighting-manifests/DeviceManifest_16_128.json"
        self.legacy = "lighting-engine/manifest/DeviceManifest_16_128.json"

    def dump(self, name, obj):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(obj), encoding="utf-8")
        return path

    def check(self):
        return scan(self.root, self.root)

    def test_shared_receiver_and_guide_are_different_findings(self):
        _, review, counts = self.check()
        self.assertEqual(counts, (2, 3, 0))
        self.assertEqual(review, ["Shared firmware guide for 0010, 0011"])
        self.dump("dashboard/AvailableDevices.json", [{"productId": 16, "bleId": 17}])
        self.assertIn("0011 check catalog ownership for 0010", self.check()[1])

    def test_file_for_another_pid_cannot_fall_back_to_a_matching_legacy_file(self):
        self.dump(self.legacy, self.doc)
        self.dump(self.product, dict(self.doc, productId=17))
        data, review, _ = self.check()
        self.assertEqual(data["0010/0010.128"], {"identity": [0x1532, 17]})
        self.assertIn("0010/0010.128 lighting file identifies 1532:0011", review)

    def test_layout_changes_without_a_version_bump(self):
        self.dump(self.legacy, self.doc)
        old, _, _ = self.check()
        self.layout["DeviceMaxRow"] = 7
        self.dump(self.product, self.doc)
        new, review, _ = self.check()
        self.assertEqual(list(changes(old, new)), ["~ 0010/0010.128 ledConfig_128_1"])
        self.assertTrue(any("frame dimensions" in line for line in review))

    def test_still_uses_exact_edition_wire_order_and_non_persistent_route(self):
        (self.root / "leds.tsv").write_text(
            "0010.1\tpreview\t0\t0\t0:100\t0:5:0:0:0:- 1:5:0:0:0:-\n", encoding="utf-8")
        (self.root / "led-stills.tsv").write_text(
            "0010.1.128\t1\t2\t1 0\n", encoding="utf-8")
        self.layout.update(DeviceMaxRow=1, DeviceMaxCol=2, MatrixMaxRow=1, MatrixMaxCol=2,
                           LedMatrix=[{"MatrixPos": [0, i], "DevicePos": [0, 1 - i]} for i in range(2)])
        self.doc.update(sendLightingFrameToStorage=False,
                        rzDeviceConfig={"claimInterface": 2, "rzDeviceName": "rzDevice25LedMatrix"})
        self.assertIn("0010.128 missing Studio still layout 1", self.check()[1])
        self.dump(self.product, self.doc)
        self.assertFalse(any("still" in item or "address" in item for item in self.check()[1]))
        self.doc["sendLightingFrameToStorage"] = True
        self.layout["LedMatrix"][1]["DevicePos"] = [0, 1]
        self.dump(self.product, self.doc)
        review = self.check()[1]
        self.assertTrue(any("recheck the Studio still command" in item for item in review))
        self.assertTrue(any("visual-to-device addresses" in item for item in review))

    def test_nested_layout_can_disagree_with_an_otherwise_valid_file(self):
        self.layout.update(PID=17, Layout=2)
        self.dump(self.product, self.doc)
        _, review, _ = self.check()
        self.assertIn("0010/0010.128 check embedded layout identity", review)
        self.assertIn("0010/0010.128 check edition or layout aliases", review)

    def test_missing_independent_regions_are_distinct_from_shared_leds(self):
        self.layout.update(PID=17, MatrixMaxRow=1, MatrixMaxCol=6,
                           DeviceMaxRow=1, DeviceMaxCol=6, LedRegion=[],
                           LedMatrix=[{"MatrixPos": [0, i], "DevicePos": [0, i]} for i in range(6)])
        self.dump(self.product, self.doc)
        review = self.check()[1]
        self.assertTrue(any("identifies 1532:0011 without independent LED regions" in s for s in review))
        self.assertFalse(any("share LED" in s for s in review))

    def test_repeated_records_and_multi_led_keys_do_not_authorize_an_alias(self):
        self.layout.update(MatrixMaxRow=6, MatrixMaxCol=23, LedMatrix=[
            {"MatrixPos": [3, 15], "DevicePos": [3, 14]},
            {"MatrixPos": [3, 15], "DevicePos": [3, 14]},
            {"MatrixPos": [3, 15], "DevicePos": [3, 15]},
        ])
        self.dump(self.product, self.doc)
        self.assertFalse(any("share LED" in s for s in self.check()[1]))
        self.layout["LedMatrix"].append({"MatrixPos": [2, 14], "DevicePos": [3, 14]})
        self.dump(self.product, self.doc)
        self.assertIn("0010/0010.128 ledConfig_128_1 multiple cells share LED (3, 14)", self.check()[1])

    def test_live_addresses_check_direction_visual_bounds_and_wire_bounds(self):
        (self.root / "leds.tsv").write_text(
            "0010.1\tframe\t6\t22\t0:1\t0:0:0:0:0,0,1,1:0 516:0:0:0:0,0,1,1:B5\n",
            encoding="utf-8",
        )
        self.layout.update(MatrixMaxRow=6, MatrixMaxCol=23, LedMatrix=[
            {"MatrixPos": [0, 0], "DevicePos": [0, 0]},
            {"MatrixPos": [5, 22], "DevicePos": [5, 21]},
        ])
        self.dump(self.product, self.doc)
        self.assertFalse(any("addresses" in s for s in self.check()[1]))
        first, last = self.layout["LedMatrix"]
        first["DevicePos"], last["DevicePos"] = last["DevicePos"], first["DevicePos"]
        self.dump(self.product, self.doc)
        self.assertTrue(any("visual-to-device" in s for s in self.check()[1]))
        last.update(MatrixPos=[6, 23], DevicePos=[0, 22])
        self.dump(self.product, self.doc)
        review = self.check()[1]
        self.assertTrue(any("MatrixPos outside 6 x 23" in s for s in review))
        self.assertTrue(any("DevicePos outside 6 x 22" in s for s in review))
        first["DevicePos"] = [True, 0]
        self.dump(self.product, self.doc)
        with self.assertRaisesRegex(ValueError, "numeric device field"):
            self.check()

    def test_firmware_and_resource_changes_are_separate(self):
        old, _, _ = self.check()
        self.guide["latestFirmwareInfo"]["version"] = "2"
        self.guide["resourceManifest"] = {"resources": [{"sha256": "a" * 64, "url": "ignored", "size": 8}]}
        self.dump("products/16/mw/manifest.json", self.guide)
        self.assertEqual(list(changes(old, self.check()[0])), ["~ 0010 firmware, resources"])

    def test_key_light_studio_flag_cannot_grant_a_frame_stream(self):
        self.dump("dashboard/AvailableDevices.json", [{"productId": 780}, {"productId": 781}])
        for pid in (780, 781):
            self.dump(f"products/{pid}/mw/manifest.json", {})

        def publish(pid, hardware):
            self.dump(f"lighting-engine/manifest/DeviceManifest_{pid}_0.json",
                      {"productId": pid, "vendorId": 0x1532, "isChromaStudioSupported": True,
                       "isHardwareEffectsOnly": hardware})

        publish(780, True)
        publish(781, False)
        self.assertFalse(any("recheck" in line for line in self.check()[1]))
        publish(780, False)
        publish(781, True)
        review = self.check()[1]
        self.assertTrue(any("Key Light hardware-only" in line for line in review))
        self.assertTrue(any("Aether streaming" in line for line in review))

    def test_windows_settings_link_identifies_the_receiver_and_its_driver(self):
        doc = {"wiredProductId": 1387, "dongleProductId": 1388, "isWDLSupported": True,
               "rzDeviceConfig": {"claimInterface": 5, "rzDeviceName": "AudioBillieT2Dongle"}}
        self.assertTrue(settings_only_headset(1388, 0, doc))
        self.assertFalse(settings_only_headset(1388, 128, doc))
        doc["rzDeviceConfig"]["rzDeviceName"] = "AudioBillieT2"
        self.assertTrue(settings_only_headset(1388, 128, doc))
        self.assertFalse(settings_only_headset(1387, 0, doc))
        self.assertFalse(settings_only_headset(1388, 128, dict(doc, isWDLSupported=False)))
        self.assertIsNone(settings_only_headset(0x0589, 0, doc))
        self.dump("dashboard/AvailableDevices.json", [{"productId": 1396}])
        self.dump("products/1396/mw/manifest.json", {})
        self.dump("lighting-engine/manifest/DeviceManifest_1396_0.json",
                  dict(doc, productId=1396, vendorId=0x1532))
        self.assertTrue(any("Windows Dynamic Lighting owner reader" in line for line in self.check()[1]))

    def test_board_layout_checks_header_identity_wire_and_component_order(self):
        rows = (2, 3, 7)
        cells = [{"MatrixPos": [r, c], "DevicePos": [r, c]} for r in rows for c in range(80)]
        regions = [{"RegionId": 0x80000001 + r,
                    "RegionMatrix": [{"MatrixPos": [r, c]} for c in range(80)]}
                   for r in rows]
        doc = {"LedMatrix": cells, "LedRegion": regions}
        self.assertTrue(board_headers(doc))
        self.assertFalse(board_headers(dict(doc, LedMatrix=cells[1:])))
        self.assertFalse(board_headers(dict(doc, LedRegion=regions + regions[:1])))
        regions[0]["RegionMatrix"].reverse()
        self.assertFalse(board_headers(doc))
        regions[0]["RegionMatrix"].reverse()
        regions[-1]["RegionMatrix"].append({"MatrixPos": [3, 79]})
        self.assertFalse(board_headers(doc))
        regions[-1]["RegionMatrix"].pop()
        cells[-1]["DevicePos"] = [2, 0]
        self.assertFalse(board_headers(doc))

    def test_offline_drawing_checks_keys_and_regions_independently_of_wire_order(self):
        path = self.root / "leds.tsv"
        row = "0010.1\tpreview\t0\t0\t36:100\t0:0:C8:2:0,0,1,1:- 1:0:0:0:0,0,1,1:- 2:4:0:800:0,0,1,1:-\n"
        path.write_text(row, encoding="utf-8")
        self.layout.update(
            MatrixMaxRow=1, MatrixMaxCol=3,
            LedMatrix=[{"MatrixPos": [0, col], "DevicePos": [0, 2-col]} for col in range(3)],
            LedInputMap=[{"MatrixPos": [0, 0], "InputType": "kbd", "InputData": [72, 2]}],
            LedRegion=[{"RegionId": 4, "RegionMatrix": [{"MatrixPos": [0, 2]}]}],
        )
        self.dump(self.product, self.doc)
        self.assertFalse(any("preview" in s for s in self.check()[1]))
        for other in [row.replace("C8", "48"), row.replace(":4:", ":0:"), row.replace("2:4:", "3:4:")]:
            path.write_text(other, encoding="utf-8")
            self.assertTrue(any("preview cells" in s for s in self.check()[1]))
        path.write_text(row.replace(":-", ":1"), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "preview has LED addresses"):
            self.check()

    def test_untrusted_product_paths_and_conflicting_fields_fail_closed(self):
        for bad in (True, "../32", 0, -1, 65536):
            with self.assertRaises(ValueError):
                self.dump("dashboard/AvailableDevices.json", [{"productId": bad}])
                self.check()
        path = self.dump("dashboard/AvailableDevices.json", [])
        path.write_text('[{"productId":16,"productId":17}]', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "invalid JSON"):
            self.check()
