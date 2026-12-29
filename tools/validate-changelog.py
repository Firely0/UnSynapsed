#!/usr/bin/env python3
"""Validate the display-only changelog offline before packaging a release."""

import argparse
import datetime
import json
from pathlib import Path
import re
import string

MAX_BYTES = 256 * 1024
GROUPS = {
    "categories": "mice keyboards keypads gamepads headsets mouse-docks mouse-mats rgb-controllers accessories".split(),
    "capabilities": (
        "polling-rate high-polling-rate smart-polling dpi sensitivity-stages on-the-fly-sensitivity "
        "sensitivity-clutch button-mapping snap-tap rgb-lighting chroma lighting-effects brightness "
        "linked-onboard-slots wayland-game-input multimedia-row "
        "software-snap-tap studio-lighting game-lighting ambient-lighting sleep-lighting "
        "idle-lighting smart-dimming battery oled scroll-wheel smart-reel calibration"
    ).split(),
    "connections": ["receiver", "wireless", "wired", "bluetooth"],
    "platforms": ["windows", "macos", "linux"],
}
KINDS = "new-feature improvement bug-fix compatibility breaking-change information".split()
CATALOG = Path(__file__).resolve().parents[1] / "devices" / "catalog.tsv"
ASCII_LOWER = str.maketrans(string.ascii_uppercase, string.ascii_lowercase)
ALIASES = {"wireless": "receiver", "chroma": "rgb-lighting"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def fields(obj, required, optional=()):
    require(isinstance(obj, dict), "Expected an object")
    require(set(required) <= obj.keys() <= set(required) | set(optional), "Missing or unknown fields")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "Duplicate field")
        result[key] = value
    return result


def text(value, limit, multiline=False):
    return (
        isinstance(value, str) and bool(value.strip()) and len(value.encode("utf-8")) <= limit
        and not re.search(r"[\x00-\x09\x0b-\x1f\x7f-\x9f\u061c\u200b\u200e\u200f\u2028-\u202e\u2066-\u206f\ufeff]", value)
        and (multiline or "\n" not in value)
    )


def slug(value):
    return isinstance(value, str) and len(value) <= 80 and re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", value)


def check_targets(targets, products, models):
    fields(targets, [], [*GROUPS, "models", "pids"])
    for key, values in targets.items():
        require(isinstance(values, list) and 1 <= len(values) <= 32, f"Invalid {key}")
        seen = set()
        for item in values:
            require(text(item, 120), f"Invalid {key}")
            if key == "models":
                value = item.translate(ASCII_LOWER)
                require(value in models, f"Unknown model: {item}")
            elif key == "pids":
                value = item.upper()
                require(re.fullmatch(r"[A-Fa-f0-9]{4}", item) and value in products, f"Unknown PID: {item}")
            else:
                require(item in GROUPS[key], f"Unknown {key}: {item}")
                value = ALIASES.get(item, item)
            require(value not in seen, f"Duplicate {key}: {item}")
            seen.add(value)
    if "pids" in targets and "models" in targets:
        require(
            {products[pid.upper()] for pid in targets["pids"]}
            == {name.translate(ASCII_LOWER) for name in targets["models"]},
            "Connection PIDs and models do not match",
        )


def normalized(value):
    """Ignore case and whitespace, but keep technical punctuation intact."""
    return " ".join(value.casefold().split())


def review_warnings(doc):
    """Flag strong word overlap for human review; never merge or reject by similarity."""
    previous = []
    warnings = []
    for section in doc["sections"]:
        for index, change in enumerate(section["changes"], 1):
            where = f"{section['id']} change {index}"
            terms = set(re.findall(r"[\w]+", change["text"].casefold()))
            if len(terms) >= 8:
                for old_where, old_terms in previous:
                    common = len(terms & old_terms)
                    union = len(terms | old_terms)
                    if common >= 8 and common / union >= 0.80:
                        warnings.append(f"Possible repeated change: {old_where} / {where}")
                        if len(warnings) == 20:
                            return warnings + ["Further similarity warnings omitted."]
                previous.append((where, terms))
    return warnings


def validate(raw, tag):
    require(len(raw) <= MAX_BYTES, "File exceeds 256 KiB")
    doc = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_object)
    fields(doc, ["schema_version", "version", "sections"], ["published_at", "contributors"])
    require(type(doc["schema_version"]) is int and doc["schema_version"] == 1, "Unsupported schema")
    require(isinstance(tag, str) and len(tag) <= 80, "Invalid release tag")
    version = tag[1:] if tag.startswith(("v", "V")) else tag
    require(doc["version"] == version, "Version mismatch")
    number = r"(?:0|[1-9][0-9]*)"
    require(re.fullmatch(rf"{number}\.{number}\.{number}(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?", version), "Expected a stable release")
    require(all(int(n) < 2**64 for n in version.split("+")[0].split(".")), "Invalid version")
    if (date := doc.get("published_at")) is not None:
        require(isinstance(date, str) and datetime.date.fromisoformat(date).isoformat() == date, "Invalid date")
    people = doc.get("contributors", [])
    require(isinstance(people, list) and len(people) <= 32, "Invalid contributors")
    for user in people:
        require(text(user, 39) and re.fullmatch(r"[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*", user), "Invalid contributor")
    require(len({user.lower() for user in people}) == len(people), "Duplicate contributor")
    require(isinstance(doc["sections"], list) and 1 <= len(doc["sections"]) <= 32, "Invalid section count")
    products = {
        row.split("\t")[0]: row.split("\t")[-1].translate(ASCII_LOWER)
        for row in CATALOG.read_text(encoding="utf-8").splitlines()
        if row and not row.startswith("#")
    }
    models = set(products.values())
    ids = set()
    titles = {}
    entries = {}
    total = 0
    for section in doc["sections"]:
        fields(section, ["id", "title", "icon", "changes"])
        require(slug(section["id"]) and section["id"] not in ids, "Invalid or duplicate section ID")
        ids.add(section["id"])
        require(slug(section["icon"]) and text(section["title"], 120), "Invalid heading")
        title = normalized(section["title"])
        require(title not in titles, f"Duplicate section title: {section['title']} ({titles.get(title)}, {section['id']})")
        titles[title] = section["id"]
        changes = section["changes"]
        require(isinstance(changes, list) and 1 <= len(changes) <= 64, "Invalid change count")
        total += len(changes)
        require(total <= 256, "Too many changes")
        for index, change in enumerate(changes, 1):
            fields(change, ["text", "type"], ["targets"])
            value = change["text"]
            require(text(value, 2048, True) and len(value.removesuffix("\n").split("\n")) <= 24, "Invalid change text")
            require(change["type"] in KINDS, "Invalid change type")
            check_targets(change.get("targets", {}), products, models)
            key = normalized(value)
            where = f"{section['id']} change {index}"
            require(key not in entries, f"Duplicate change text: {entries.get(key)} / {where}")
            entries[key] = where
    return doc


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path)
    parser.add_argument("tag")
    args = parser.parse_args()
    try:
        with args.file.open("rb") as source:
            doc = validate(source.read(MAX_BYTES + 1), args.tag)
    except (ValueError, OSError, TypeError, RecursionError) as exc:
        parser.exit(1, f"Invalid changelog: {exc}\n")
    for warning in review_warnings(doc):
        print(f"Review warning: {warning}")
    print("Changelog authoring checks passed.")
