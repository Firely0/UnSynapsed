"""Regenerate the desktop fallback fonts. Only run when changing the glyph set.

Use fonttools==4.61.1. Pass --download to fetch the six pinned source fonts
or pass a local directory containing those files. Builds use the committed
subsets and never run this tool.
"""

import argparse
import hashlib
import io
import json
import logging
from pathlib import Path
from urllib.parse import quote
from urllib.request import urlopen

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "assets/languages/fonts"
REVISION = "ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9"
SOURCES = {
    "Base": ("en", "bfb7bb691513f12e734dc346c03a03f784912432d7e3fa8e56efcf906fe86b3d"),
    "Thai": ("th", "5a1c559bb539583c8a1fd99d1c5b9491e5e14478c9cd2bd0970d5c3096cc9ef8"),
    "JP": ("ja", "c2f3b4d463500a2ddcd3849cded1fceeb9fd6d1c32e6cbecd568453ba50fc68f"),
    "SC": ("zh-CN", "a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da"),
    "TC": ("zh-TW", "864727d210d54f2537bbe23b3a839436c3992af72de9322af5270897246bd44f"),
    "KR": ("ko", "194018e6b2b293a7964f037b25c0249ce1418bc9ab3c971060a03aa57861e252"),
}
NAMES = set("English Français Italiano Deutsch Español (España) Português (Brasil) "
            "Русский Polski Українська Türkçe 日本語 简体中文 繁體中文 한국어 ภาษาไทย Română")


def source(script, directory, expected):
    name = "NotoSans" + ("" if script == "Base" else script)
    axes = "wdth,wght" if script in ("Base", "Thai") else "wght"
    path = f"{name}[{axes}].ttf"
    if directory:
        data = (directory / path).read_bytes()
    else:
        url = f"https://raw.githubusercontent.com/google/fonts/{REVISION}/ofl/{name.lower()}/{quote(path)}"
        with urlopen(url, timeout=60) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"Unexpected source for {path}")
    return TTFont(io.BytesIO(data), recalcTimestamp=False)


def characters(script, code, catalog):
    if script == "Base":
        common = set.union(NAMES, *catalog.values())
        return ({ord(c) for c in common if ord(c) < 0x600 or 0x1E00 <= ord(c) <= 0x22FF}
                | set(range(0x20, 0x250)) | set(range(0x400, 0x530)))
    if script == "Thai":
        return set(range(0xE00, 0xE80))
    # User-entered names need more characters than the interface itself.
    # Include modern Hangul and the common Han repertoires in their
    # regional faces, along with kana, punctuation and full-width forms.
    if script == "KR":
        return set(range(0xAC00, 0xD7A4)) | set(range(0x1100, 0x1200)) | set(range(0x3130, 0x3190))
    points = set(map(ord, catalog[code] | NAMES))
    points.update(range(0x3000, 0x3100))
    points.update(range(0xFF01, 0xFFF0))
    # JIS X 0208 and GB 2312 level 1, plus frequent Big5 characters.
    codec, lead, end = {"JP": ("euc_jp", 0xB0, 0xD0), "SC": ("gb2312", 0xB0, 0xD8),
                        "TC": ("big5", 0xA4, 0xC7)}[script]
    for hi in range(lead, end):
        for lo in range(0x40 if script == "TC" else 0xA1, 0xFF):
            points.update(map(ord, bytes([hi, lo]).decode(codec, errors="ignore")))
    extra = set(map(ord, "↑→↓←⌘⇄∶")) if script == "JP" else set()
    return {n for n in points if 0x2E00 <= n <= 0x9FFF or n >= 0xF900} | extra


def make_subset(font, script, points):
    options = subset.Options()
    options.recalc_timestamp = False
    options.hinting = False
    options.layout_features = (["ccmp", "locl", "calt", "kern", "mark", "mkmk", "liga", "rlig"]
                               if script in ("Base", "Thai") else [])
    selection = subset.Subsetter(options)
    selection.populate(unicodes=points)
    selection.subset(font)
    axes = {a.axisTag: 400 if a.axisTag == "wght" else 100 for a in font["fvar"].axes}
    instancer.instantiateVariableFont(
        font, axes, inplace=True, overlap=instancer.OverlapMode.KEEP_AND_DONT_SET_FLAGS
    )
    # Retain the copyright and license, and give the derivative its own name.
    for record in font["name"].names:
        if record.nameID in (1, 2, 3, 4, 6, 16, 17, 25):
            name = "Regular" if record.nameID in (2, 17) else f"UnSynapsed UI {script}"
            if record.nameID == 6:
                name = name.replace(" ", "")
            record.string = name.encode(record.getEncoding())
    data = io.BytesIO()
    font.save(data)
    return data.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--download", action="store_true")
    group.add_argument("--source", type=Path, help="directory with original TTF filenames")
    args = parser.parse_args()
    logging.getLogger("fontTools").setLevel(logging.ERROR)
    catalog = {}
    for path in (ROOT / "locales").glob("*.json"):
        catalog[path.stem] = set("".join(json.loads(path.read_text(encoding="utf8")).values()))
    files = {}
    for script, (code, digest) in SOURCES.items():
        font = source(script, args.source, digest)
        files[OUTPUT / f"{script}.ttf"] = make_subset(font, script, characters(script, code, catalog))
    for path, data in files.items():
        if not path.exists() or path.read_bytes() != data:
            print(f"Updating {path.name}")
            path.write_bytes(data)


if __name__ == "__main__":
    main()
