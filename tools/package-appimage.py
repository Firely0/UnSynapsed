#!/usr/bin/env python3
"""Build the Linux x64 AppImage from the same executable as the portable archive."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import tomllib


ROOT = Path(__file__).resolve().parents[1]
NAME = "UnSynapsed-Linux-x64.AppImage"
TAG = "20251108"
RUNTIME_FILES = {
    "runtime-x86_64": (
        f"https://github.com/AppImage/type2-runtime/releases/download/{TAG}/runtime-x86_64",
        "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d",
    ),
    "LICENSE.runtime": (
        f"https://raw.githubusercontent.com/AppImage/type2-runtime/{TAG}/LICENSE",
        "aa154fc9070614bbe7921f89db11efd1dba7a1f3a41685958110e2230f9c0ca1",
    ),
}


def runtime_files(folder, download):
    for name, (url, digest) in RUNTIME_FILES.items():
        path = folder / name
        if download:
            subprocess.run(["curl", "-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https",
                            "--max-filesize", "4194304", "--retry", "3", "--max-time", "60",
                            "--output", path, url], check=True)
        if (path.is_symlink() or not path.is_file() or path.stat().st_size > 4194304
                or hashlib.sha256(path.read_bytes()).hexdigest() != digest):
            raise ValueError(f"Unexpected AppImage input: {name}")


def rust_notices(dest):
    """Include notices for locked Linux dependencies, excluding development edges."""
    data = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--filter-platform",
        "x86_64-unknown-linux-gnu", "--locked", "--offline",
    ], cwd=ROOT))
    nodes = {n["id"]: n["deps"] for n in data["resolve"]["nodes"]}
    pending = [data["resolve"]["root"]]
    selected = set()
    while pending:
        package = pending.pop()
        if package not in selected:
            selected.add(package)
            pending.extend(dep["pkg"] for dep in nodes[package]
                           if any(k["kind"] != "dev" for k in dep["dep_kinds"]))
    # Some crates declare Apache-2.0 without shipping its standard terms.
    # Reuse the full text from a locked dependency for those packages.
    standard = next(Path(p["manifest_path"]).with_name("LICENSE-APACHE")
                    for p in data["packages"] if p["name"] == "anyhow" and p["id"] in selected)
    copy(standard, dest / "licenses/Apache-2.0.txt")
    notice = re.compile(r"^(?:(?:un)?licen[cs]es?|copy(?:ing|rights?)|notices?|patents?|"
                        r"acknowledgements?)(?:$|[._ -])", re.I)
    index = []
    for p in data["packages"]:
        if p["id"] not in selected or not p["source"]:
            continue
        name = f'{p["name"]}-{p["version"]}'
        source = Path(p["manifest_path"]).parent
        paths = {f for f in source.rglob("*") if notice.match(f.name)}
        if p["license_file"]:
            paths.add(source / p["license_file"])
        if not paths and "Apache-2.0" not in (p["license"] or ""):
            raise ValueError(f"No license text found for {name}")
        if p["name"] == "epaint_default_fonts":
            paths.update((source / "fonts").glob("*.txt"))
        for f in sorted(paths):
            if f.is_file() and not f.is_symlink() and f.resolve().is_relative_to(source):
                copy(f, dest / "licenses" / name / f.relative_to(source))
        authors = ", ".join(re.sub(r"\s*<[^>]*>", "", a).strip() for a in p["authors"])
        index.append(f'{name}  {p["license"] or p["license_file"]}  {authors}'.rstrip())
    intro = ("The licenses directory includes notices from the locked Rust crates. "
             "For crates that declare Apache-2.0 without a copy, see licenses/Apache-2.0.txt.\n\n")
    listing = dest / "THIRD-PARTY-NOTICES.txt"
    listing.write_text(intro + "\n".join(sorted(index)) + "\n", "utf-8")
    listing.chmod(0o644)


def copy(source, dest, mode=0o644):
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, dest)
    dest.chmod(mode)


def bundle_keyboard_libraries(root, doc, sysroot):
    # winit loads XKB at runtime, so checking the ELF dependencies alone
    # misses these libraries. Set RUNPATH on the image copies only. Changing
    # LD_LIBRARY_PATH would affect programs launched by shortcuts and macros.
    libs = root / "usr/lib"
    for package, name in [
        ("libxkbcommon0", "libxkbcommon.so.0"),
        ("libxcb-xkb1", "libxcb-xkb.so.1"),
        ("libxkbcommon-x11-0", "libxkbcommon-x11.so.0"),
    ]:
        source = sysroot / "usr/lib/x86_64-linux-gnu" / name
        copy(source, libs / name)
        copy(sysroot / "usr/share/doc" / package / "copyright",
             doc / "licenses" / package / "copyright")
    subprocess.run(["patchelf", "--set-rpath", "$ORIGIN", libs / "libxkbcommon-x11.so.0"],
                   check=True)
    subprocess.run(["patchelf", "--set-rpath", "$ORIGIN/usr/lib", root / "AppRun"], check=True)


def assemble(binary, runtime, root, sysroot):
    with binary.open("rb") as f:
        elf = f.read(20)
    if (elf[:7] != b"\x7fELF\x02\x01\x01" or elf[18:20] != b"\x3e\x00"
            or elf[8:10] == b"AI"):
        raise ValueError("Expected a raw Linux x86-64 executable")
    version = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))["package"]["version"]
    # The updater distinguishes this entry point from a standalone copy.
    copy(binary, root / "AppRun", 0o755)
    (root / "usr/bin").mkdir(parents=True)
    (root / "usr/bin/UnSynapsed").symlink_to("../../AppRun")
    icon = "usr/share/icons/hicolor/256x256/apps/unsynapsed.png"
    copy(ROOT / "assets/sidewinder.png", root / icon)
    (root / "unsynapsed.png").symlink_to(icon)
    (root / ".DirIcon").symlink_to(icon)
    entry = root / "io.github.remesis.UnSynapsed.desktop"
    entry.write_text(f"""[Desktop Entry]
Type=Application
Name=UnSynapsed
Exec=UnSynapsed
Icon=unsynapsed
Terminal=false
Categories=Settings;HardwareSettings;
X-AppImage-Version={version}
""", "utf-8")
    copy(entry, root / "usr/share/applications" / entry.name)
    metainfo = "io.github.remesis.UnSynapsed.metainfo.xml"
    copy(ROOT / metainfo, root / "usr/share/metainfo" / metainfo)
    doc = root / "usr/share/doc/UnSynapsed"
    for path in [
        "LICENSE", "README.md", "CONTRIBUTING.md", "docs/guide.md",
        "docs/automatic-audio-switching.md", "docs/hs80-protocol-notice.txt",
        "docs/system-audio.md", "docs/usb-audio.md", "docs/controller-input.md",
        "docs/blade.md", "docs/hyperboost.md", "docs/cooling.md",
        "docs/switchblade.md", "docs/legacy-usb.md", "docs/firmware-listings.md",
        "docs/case-lighting.md", "docs/game-lighting.md", "docs/keyboard-lighting.md",
        "docs/basilisk-v3-pro-smart-dimming.md", "docs/catalog-audit.md",
        "docs/local-api.md", "docs/local-api.openapi.json", "docs/controls.md",
        "integrations/wayland/README.md", "assets/sidewinder.png",
        "assets/devices/README.md", "assets/audio/README.md", "assets/unicode-license.txt",
        "assets/languages/flags/LICENSE.md", "assets/languages/fonts/OFL.txt",
        "release/public-key.hex", "tools/verify-release.py",
    ]:
        copy(ROOT / path, doc / path)
    # Keep the optional library and its example out of the single-file app.
    landing = doc / "integrations/chroma/README.md"
    landing.parent.mkdir(parents=True)
    landing.write_text(
        "# Native Chroma client\n\n"
        "For the library, header and example use the Linux portable archive. "
        f"[View the integration guide](https://github.com/remesis/UnSynapsed/blob/v{version}/integrations/chroma/README.md).\n",
        "utf-8",
    )
    landing.chmod(0o644)
    rules = sorted((ROOT / "devices").glob("*-unsynapsed-*.rules"))
    if not rules:
        raise ValueError("Linux device rules missing")
    for rule in rules:
        copy(rule, doc / "devices" / rule.name)
    copy(runtime / "LICENSE.runtime", doc / "LICENSE.runtime")
    rust_notices(doc)
    bundle_keyboard_libraries(root, doc, sysroot)
    # Files belong to root in the image even when built with a private umask.
    entry.chmod(0o644)
    root.chmod(0o755)
    for directory in root.rglob("*"):
        if directory.is_dir() and not directory.is_symlink():
            directory.chmod(0o755)


def build(binary, runtime, sysroot):
    output = binary.with_name(NAME)
    if output.exists() or output.is_symlink():
        raise ValueError(f"Output already exists: {output}")
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        runtime_files(runtime or work, runtime is None)
        assemble(binary, runtime or work, work / "AppDir", sysroot)
        subprocess.run([
            "mksquashfs", work / "AppDir", work / "payload", "-comp", "zstd",
            "-all-root", "-no-xattrs", "-noappend", "-no-progress", "-quiet",
            "-mkfs-time", "0", "-all-time", "0", "-processors", "2",
        ], check=True, env={k: v for k, v in os.environ.items() if k != "SOURCE_DATE_EPOCH"})
        with output.open("xb") as dest:
            for path in [(runtime or work) / "runtime-x86_64", work / "payload"]:
                with path.open("rb") as source:
                    shutil.copyfileobj(source, dest)
        output.chmod(0o755)
    print(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="Linux x64 executable in a clean staging directory")
    parser.add_argument("--sysroot", type=Path, default=Path("/"),
                        help="Ubuntu amd64 root with XKB libraries and copyright notices")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--runtime-dir", type=Path, help="Offline folder with runtime-x86_64 and LICENSE.runtime")
    group.add_argument("--download-runtime", action="store_true", help="Fetch the pinned runtime and license")
    args = parser.parse_args()
    try:
        build(args.binary, args.runtime_dir, args.sysroot)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"AppImage build failed: {error}\n")
