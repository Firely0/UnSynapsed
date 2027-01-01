# Preparing a release

[Contributing](../CONTRIBUTING.md) · [Verify a download](guide.md#verify-a-download)

## Prepare release notes

Write the GitHub body in Markdown using the [example](release-notes-template.md) if useful. Before building, prepare and validate the [bundled English notes](changelog-agent.md) for the same version. Device filters belong in the [JSON targets](changelog-schema.md#device-highlights). Confirm the installed notes work offline and keep GitHub previews separate from update verification.

## Build and inspect

1. Match the version in `Cargo.toml` to the intended release tag. Run the native checks and collect artifacts from the same commit on all platforms.
2. Review the test results and the [hardware testing limits](guide.md#validation-and-limits). Record which devices and connections you actually tested.
3. Package each binary with the documentation, embedded artwork notices, license, third-party notices and verification files. Include all five optional Linux access rules from `devices/`. Preserve the source paths of the user guides and notices. Check the links to `docs/hyperboost.md`, `integrations/wayland/README.md` and `docs/automatic-audio-switching.md`, including its `docs/hs80-protocol-notice.txt`, in both the portable archives and the AppImage. The Linux executable can export the matching focus helpers. Check that the extracted executable matches the standalone binary byte for byte and runs with its original permissions.
4. **Keep every binary and archive at or below 128 MiB (134,217,728 bytes) for direct updates from 0.1.0.** That version checks every size in the signed manifest before offering an update on any platform. The updater and release tools accept up to 256 MiB per file starting with 0.2.0. If any file exceeds the old limit, tell users on 0.1.0 to update manually or install 0.2.0 first.

### Optional Chroma client kit

Native checks run the client against private loopback test servers. The build workflow also uploads a staged `chroma-kit-<OS>` artifact. Keep the ordinary app candidates separate for standalone updates.

For each portable archive, extract the kit from the same successful run into `integrations/chroma/`, retaining its license, guide, C header and sample. Keep both `x64` and `Win32` subdirectories on Windows. Verify that the Mac library contains both architectures and passes ad hoc signature verification. Compare every extracted library with its corresponding candidate. Include `docs/game-lighting.md` and `docs/system-audio.md` in all portable archives. The archive signature covers the kit. Do not register the library or put a copy in a game folder.

For a local build use `python3 tools/check-chroma.py --stage <new-directory>` with CMake, a C++20 compiler, Python 3.9+ and the locked Rust cache. Windows requires both compiler targets. The secure transport test uses OpenSSL or LibreSSL to make a temporary localhost certificate trusted only by its own test client. On Windows the script can also use the copy in a standard Git for Windows installation.

### Linux x64 AppImage

Update the newest release in the [AppStream metadata](../io.github.remesis.UnSynapsed.metainfo.xml) with the version, date, release link and a short summary before building. Check that the screenshot URLs and dimensions match the [store images](screenshots/).

Collect `UnSynapsed-Linux-x64.AppImage` alongside the Linux executable in `candidates-Linux`. CI compares their catalog output. Check a normal launch on a Linux desktop. The packager sets a relative library search path on `squashfs-root/AppRun` for the bundled XKB libraries. The portable executable remains unchanged. Also check the five optional rules, the AppStream metadata in `squashfs-root/usr/share/metainfo/` and third-party notices in `squashfs-root/usr/share/doc/UnSynapsed/`.

Run `appstreamcli validate-tree --strict --no-net squashfs-root` on the extracted AppImage. This checks the installed metadata and launcher offline. Open the four image URLs separately to verify the gallery.

For a release build, run `cargo fetch --locked` and then `bash tools/build-linux.sh` from a clean checkout on an Ubuntu 24.04 amd64 host with Docker, the CI Rust toolchain, Python 3.11+, `curl`, `squashfs-tools`, `patchelf`, `appstream` and `desktop-file-utils`. The script builds the executable and native Chroma kit in an offline Ubuntu 22.04 container and takes the XKB libraries and notices from that same environment. It checks the catalog on both systems and validates the packaged AppStream and desktop files. Collect `candidates/` and `chroma-kit/` together.

For a packaging check with an existing executable, pass `--sysroot PATH` to select the matching Ubuntu root containing the XKB libraries and notices. Omitting it uses the host libraries, which can require a newer glibc. The [packager](../tools/package-appimage.py) verifies both the [upstream x86-64 runtime](https://github.com/AppImage/type2-runtime/releases/tag/20251108) and its license against pinned SHA-256 values.

```sh
python3 tools/package-appimage.py ../staging/UnSynapsed-Linux-x64 --runtime-dir ../runtime
```

Provide `runtime-x86_64` and `LICENSE.runtime` (the upstream tag’s `LICENSE`) in that folder. On a connected build machine, replace `--runtime-dir ../runtime` with `--download-runtime` to fetch the two files using curl. The packager leaves the original executable in place for the portable archive.

## Sign offline

The updater uses the repository in `Cargo.toml` and the Ed25519 public key compiled from [release/public-key.hex](../release/public-key.hex). Keep the private key outside the repository and CI. Changing the public key requires a separate trust transition for existing installations.

Place only the binaries, their matching portable archives and the Linux x64 AppImage in an empty directory outside the repository. Keep the executable names below. Archive names use the same platform and architecture with `.zip` instead of `.exe` on Windows or `.tar.gz` appended on Linux and macOS. The [signer](../tools/sign-release.py) uses the package version in `Cargo.toml`. It accepts an encrypted Ed25519 PKCS#8 PEM or a Windows user-protected `.dpapi` file containing the protected raw key.

```sh
python -m pip install "cryptography>=41"
python tools/sign-release.py --key /path/to/encrypted-key.pem ../staging
```

Signing needs Python 3.11 or newer and, for DPAPI, `pywin32`. The app itself requires neither Python nor a signing key.

The updater expects `UnSynapsed-release.json` (up to 16 KiB) and `UnSynapsed-release.json.sig` (the raw 64-byte Ed25519 signature over the exact JSON bytes). The manifest uses schema 1, product `UnSynapsed`, a version matching the release tag without its optional `v`, and an `assets` array. Each entry contains `name`, `size` in bytes and `sha256` in hex. The selected entry must match the platform executable and GitHub metadata.

| Platform | Intel/AMD 64-bit | ARM64 |
| --- | --- | --- |
| Windows | `UnSynapsed-Windows-x64.exe` | `UnSynapsed-Windows-arm64.exe` |
| Linux | `UnSynapsed-Linux-x64` or `UnSynapsed-Linux-x64.AppImage` | `UnSynapsed-Linux-arm64` |
| macOS | `UnSynapsed-macOS-x64` | `UnSynapsed-macOS-arm64` |

These names specify the updater's accepted targets. This release provides Windows x64, Linux x64 and both macOS architectures. Sign the Linux x64 AppImage as a separate asset alongside the portable executable and archive.

## Check the release

Run the [offline verifier](../tools/verify-release.py) against every staged binary, archive and AppImage using the trusted public key. Check that the release notes link to the correct guide and describe the builds actually provided. Publish the reviewed files, their detached signatures and both manifest files together. Download them again and repeat verification.
