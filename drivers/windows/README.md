# UnSynapsed Controls for Windows

This optional x64 driver lets UnSynapsed suppress selected accessory actions without Razer software. The app can run without this driver. Profiles stored in hardware and ordinary device configuration do not use it.

**Development status** · The driver builds and passes package validation. The output is unsigned. A Microsoft-signed package and tests on physical accessories are still required. The desktop app and its updater never install or load this component.

## Scope

The extension INF names 46 individual HID collections. It leaves the Windows HID, keyboard and mouse drivers in place.

| Device | USB product IDs | Interfaces | Eligible controls |
| --- | --- | --- | --- |
| 27 keyboard models | 36 wired or receiver IDs in [protocol.rs](protocol.rs) | 02 | Vertical wheel steps |
| Tartarus V2 and Pro | 022B, 0244 | 00, 01 collection 01, 02 | Keypad buttons, thumbstick directions, wheel click and steps |
| Naga Hex V2 and Chroma | 0050, 0053 | 01 collection 01, 02 | Seven or twelve side buttons |

The app resolves the USB container and each expected HID service. The driver checks the exact hardware ID and setup class independently. Each control channel is a child of its own HID collection. The app opens all required channels, verifies them and requests a mask of fixed positions on the selected device. A partial setup cannot fall back to a different filter. See [local playback](../../docs/guide.md#local-playback) for the test and activation steps.

The Rust policy and wire format are shared with the desktop tests. The KMDF adapter in C registers the filter, handles device lifetime and forwards ordinary input. No class-wide filters are registered. The interface accepts no arbitrary scan codes and has no command to generate input. The app handles assignments and output.

Only one interactive console client can hold a channel. Close, power loss, an invalid exchange, a full queue or a missed one-second lease ends interception of new presses. A press already withheld stays paired with its release. Each channel holds at most 64 selected transitions in memory. Nothing is written to disk. Reconnect the device if a process crash interrupts a temporary firmware mode.

## Build and check

Use Windows x64, stable Rust for MSVC, Visual Studio 2022 C++ Build Tools, and the Windows SDK and WDK for 10.0.26100.0. The driver targets Windows 10 version 1903 or later with KMDF 1.27. From the repository root, run

```powershell
cargo test --locked local::replacement
.\drivers\windows\Build.ps1
```

The script accepts `-SdkRoot`, `-WdkRoot` and `-Output`. For the extracted Microsoft.Windows.WDK.x64 NuGet package, pass its `c` directory as the WDK root. Each run builds into a fresh folder under `dist/controls-x64/` by default. The script runs the Rust policy and ABI tests, compiles the driver, checks the INF and imported APIs, then uses Inf2Cat to create a catalog. No administrator privileges or device access are needed for these checks.

## Before distribution

Follow [Microsoft's driver signing policy](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/kernel-mode-code-signing-policy--windows-vista-and-later-) and [hardware program requirements](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/hardware-program-register). The desktop release signature covers a different artifact. Keep the driver out of desktop archives and update payloads.

For a [hardware dashboard test submission](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/code-signing-attestation), run the build with `-PrepareSubmission`. The linker temporarily uses a fresh folder in `%SystemRoot%\Temp` to keep user paths out of the public symbols. The script leaves the full PDB in the private build directory and creates `UnSynapsedControls-unsigned.cab` with the INF, SYS, catalog and public PDB in one subdirectory. It does not sign, upload or install anything.

Inspect the cabinet before signing. Keep the matching full symbols for crash analysis. Treat a test signature as a testing milestone only. Follow the current hardware compatibility program and HLK requirements for a production release.

On a clean Windows test machine, verify the signed package with Secure Boot and Memory Integrity enabled. Check each supported physical interface with Synapse and its drivers absent. Record the product ID, connection, firmware, operating system and test result.

- Check normal behavior with the app closed and during **Test inputs**. A separate typing keyboard, pointing mouse and paired receiver device must stay unaffected.
- Test one direction, both directions, simultaneous clicks and turns, diagonals, repeated presses and switching between boot and extended reports. Check the original action and the replacement separately.
- Test unplug, lock, sleep, application exit, a stalled client, active controls during stop, and a second connection of the same model. Make sure a new session requires another test.
- Verify that removing the accessory package returns the device to its Windows drivers and preserves onboard profiles.
