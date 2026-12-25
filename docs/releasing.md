# Preparing a release

[Contributing](../CONTRIBUTING.md) · [Verify a download](guide.md#verify-a-download)

## Build and inspect

1. Match the version in `Cargo.toml` to the intended release tag. Run the native checks and collect artifacts from the same commit on all platforms.
2. Review the test results and the [hardware testing limits](guide.md#validation-and-limits). Record which devices and connections you actually tested.
3. Package each binary with the documentation, embedded artwork notices, license, third-party notices and verification files. Include all five optional Linux access rules from `devices/`. Check that the extracted executable matches the standalone binary byte for byte and runs with its original permissions.
4. **Keep every binary and archive at or below 128 MiB (134,217,728 bytes) for direct updates from 0.1.0.** That version checks every size in the signed manifest before offering an update on any platform. The updater and release tools accept up to 256 MiB per file starting with 0.2.0. If any file exceeds the old limit, tell users on 0.1.0 to update manually or install 0.2.0 first.

## Sign offline

The updater uses the repository in `Cargo.toml` and the Ed25519 public key compiled from [release/public-key.hex](../release/public-key.hex). Keep the private key outside the repository and CI. Changing the public key requires a separate trust transition for existing installations.

Place only the binaries and their matching portable archives in an empty directory outside the repository. Keep the executable names below. Archive names use the same platform and architecture with `.zip` instead of `.exe` on Windows or `.tar.gz` appended on Linux and macOS. The [signer](../tools/sign-release.py) uses the package version in `Cargo.toml`. It accepts an encrypted Ed25519 PKCS#8 PEM or a Windows user-protected `.dpapi` file containing the protected raw key.

```sh
python -m pip install "cryptography>=41"
python tools/sign-release.py --key /path/to/encrypted-key.pem ../staging
```

Signing needs Python 3.11 or newer and, for DPAPI, `pywin32`. The app itself requires neither Python nor a signing key.

The updater expects `UnSynapsed-release.json` (up to 16 KiB) and `UnSynapsed-release.json.sig` (the raw 64-byte Ed25519 signature over the exact JSON bytes). The manifest uses schema 1, product `UnSynapsed`, a version matching the release tag without its optional `v`, and an `assets` array. Each entry contains `name`, `size` in bytes and `sha256` in hex. The selected entry must match the platform executable and GitHub metadata.

| Platform | Intel/AMD 64-bit | ARM64 |
| --- | --- | --- |
| Windows | `UnSynapsed-Windows-x64.exe` | `UnSynapsed-Windows-arm64.exe` |
| Linux | `UnSynapsed-Linux-x64` | `UnSynapsed-Linux-arm64` |
| macOS | `UnSynapsed-macOS-x64` | `UnSynapsed-macOS-arm64` |

These names specify the updater's accepted targets. The 0.3.0 release provides Windows x64, Linux x64 and both macOS architectures.

## Check the release

Run the [offline verifier](../tools/verify-release.py) against every staged binary and archive using the trusted public key. Check that the release notes link to the correct guide and describe the builds actually provided. Publish the reviewed files, their detached signatures and both manifest files together. Download them again and repeat verification.

## Prepare release notes

Keep GitHub Markdown independent of application targeting. Follow the [agent guide](changelog-agent.md) and [JSON schema](changelog-schema.md). Validate the separate JSON against the intended version, then upload it as `UnSynapsed-changelog.json` alongside the release. This display-only asset does not replace the signed update manifest or executable verification. Missing or invalid JSON falls back to existing release notes.
