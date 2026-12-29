#!/usr/bin/env bash
# Run from a clean checkout on a Linux x86-64 builder after cargo fetch --locked.
# Keep the application, native Chroma kit and dynamically loaded XKB libraries
# on the same Ubuntu 22.04 ABI, even when the build host is newer.
set -euo pipefail

build_image=$(docker build --quiet - <<'BUILD'
FROM ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    ca-certificates cmake g++ libxkbcommon-x11-0 make openssl pkg-config python3
BUILD
)

# Mount the sources read-only and share only the registry from Cargo's home.
# Local Chroma integration tests use loopback inside this offline container.
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir candidates
run=(docker run --rm --network none --user "$(id -u):$(id -g)" --cap-drop ALL
    -e HOME=/tmp -e LANG=C.UTF-8 -v "$work:/out" -v "$PWD/candidates:/candidates")
"${run[@]}" -i -v "$PWD:/work:ro" -w /work \
    -v "$(rustc --print sysroot):/opt/rust:ro" \
    -v "${CARGO_HOME:-$HOME/.cargo}/registry:/tmp/registry" \
    -e CARGO_HOME=/tmp -e CARGO_TARGET_DIR=/tmp/target -e CARGO_PROFILE_DEV_DEBUG \
    -e UNSYNAPSED_BUILD_SHA "$build_image" bash -eu <<'COMPILE'
export PATH="/opt/rust/bin:$PATH"
python3 tools/check-chroma.py --stage /out/chroma-kit
cargo build --release --locked --offline
cp /tmp/target/release/UnSynapsed /candidates/UnSynapsed-Linux-x64
/candidates/UnSynapsed-Linux-x64 --catalog > /out/catalog.txt
cd /
cp -L --parents usr/lib/x86_64-linux-gnu/{libxkbcommon.so.0,libxcb-xkb.so.1,libxkbcommon-x11.so.0} \
    usr/share/doc/{libxkbcommon0,libxcb-xkb1,libxkbcommon-x11-0}/copyright /out
COMPILE

# Packaging uses the host's Python and squashfs tools. Check startup on both
# systems before exporting the optional client kit.
app=candidates/UnSynapsed-Linux-x64
python3 tools/package-appimage.py "$app" --sysroot "$work" --download-runtime
"${run[@]}" "$build_image" "/$app.AppImage" --appimage-extract-and-run --catalog > "$work/jammy.txt"
"$app" --catalog > "$work/portable.txt"
"$app.AppImage" --appimage-extract-and-run --catalog > "$work/image.txt"
test -s "$work/catalog.txt"
for format in jammy portable image; do
    cmp "$work/catalog.txt" "$work/$format.txt"
done
image="$PWD/$app.AppImage"
(cd "$work" && "$image" --appimage-extract > /dev/null)
appstreamcli validate-tree --strict --no-net "$work/squashfs-root"
desktop-file-validate "$work/squashfs-root/usr/share/applications/io.github.remesis.UnSynapsed.desktop"
mv -T "$work/chroma-kit" chroma-kit
