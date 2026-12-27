"""Focused offline authoring checks; no network or device access."""
import copy
import json
from pathlib import Path
import runpy
import unittest

validator = runpy.run_path(str(Path(__file__).with_name("validate-changelog.py")))
validate = validator["validate"]
review_warnings = validator["review_warnings"]


def fixture():
    return {
        "schema_version": 1,
        "version": "1.2.3",
        "sections": [
            {
                "id": "input",
                "title": "Input controls",
                "icon": "polling",
                "changes": [{"text": "Updated input.", "type": "improvement"}],
            },
            {
                "id": "lighting",
                "title": "Lighting",
                "icon": "lighting",
                "changes": [{"text": "Updated lighting.", "type": "bug-fix"}],
            },
        ],
    }


def check(doc):
    return validate(json.dumps(doc).encode("utf-8"), "v1.2.3")


class ChangelogAuthoringTests(unittest.TestCase):
    def test_valid_and_duplicate_titles(self):
        doc = fixture()
        self.assertEqual(check(doc), doc)
        doc["sections"][1]["title"] = " INPUT   controls "
        with self.assertRaisesRegex(ValueError, "Duplicate section title"):
            check(doc)

    def test_duplicate_text_even_with_different_target(self):
        doc = fixture()
        item = doc["sections"][1]["changes"][0]
        item.update(text=" UPDATED  input. ", targets={"categories": ["mice"]})
        with self.assertRaisesRegex(ValueError, "Duplicate change text"):
            check(doc)

    def test_duplicate_id_still_rejected(self):
        doc = fixture()
        doc["sections"][1]["id"] = "input"
        with self.assertRaisesRegex(ValueError, "duplicate section ID"):
            check(doc)

    def test_invalid_device_target_still_rejected(self):
        doc = fixture()
        doc["sections"][0]["changes"][0]["targets"] = {"models": ["Unknown test model"]}
        with self.assertRaisesRegex(ValueError, "Unknown model"):
            check(doc)

    def test_similarity_only_warns_and_does_not_mutate(self):
        doc = fixture()
        doc["sections"][0]["changes"][0]["text"] = (
            "The verified profile retains its saved polling rate when the receiver disconnects."
        )
        doc["sections"][1]["changes"][0]["text"] = (
            "The verified profile retains its saved polling rate when the receiver reconnects."
        )
        snapshot = copy.deepcopy(doc)
        self.assertEqual(check(doc), snapshot)
        self.assertTrue(review_warnings(doc))
        self.assertEqual(doc, snapshot)
        self.assertFalse(review_warnings(fixture()))


if __name__ == "__main__":
    unittest.main()
