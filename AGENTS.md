# Working on UnSynapsed

UnSynapsed is a Rust desktop app built with egui for Windows, Linux and macOS. Device configuration works offline without Synapse, an account or telemetry. Keep network features such as update checks and LAN discovery user-initiated.

Read [CONTRIBUTING.md](CONTRIBUTING.md) and the `//!` headers of the modules you touch. Check related issues, pull requests and existing tests. For UI changes, follow the [translation guide](locales/README.md). For device changes, start with the [catalog audit](docs/catalog-audit.md) and [device implementation guide](docs/adding-a-mouse.md).

## Protect real hardware

**Start with a simulation.** Launching the desktop app can restore settings and resume saved automations. Use `ui::offscreen_frame` for UI work and a mock transport for protocol tests. Automated tests must never open physical devices or modify a user's library.

- **Identify the target.** A product ID (PID) selects a protocol. Two identical devices can share it. Check the physical unit, connection, interface and receiver child. Reject ambiguous matches.
- **Require evidence for each connection.** Cite protocol documentation or capture observed behavior in a sanitized test. Never infer write support from a related model or another control. Start with identification only when evidence is missing.
- **Before a live write**, get the owner's approval for the change and recovery plan. Back up the original state. Test one reversible setting at a time. Leave firmware flashing to official tools.
- **Verify and restore.** Read the change back, restore the original and read it again. If the device only acknowledges receipt, explain what remains unknown and how to recover manually.
- **On timeout**, read back first. The write may have succeeded. Never blindly resend it or overwrite an external change during rollback. Stop and report any uncertainty about identity or restoration.

## Choose a diagnostic

Use the hexadecimal **connection PID** for device commands. In PowerShell, pipe output to `Out-String` to wait for the desktop executable, as in `.\UnSynapsed.exe --catalog keyboard | Out-String`.

| Question | Command | Scope |
| --- | --- | --- |
| What does this build support? | `--catalog [FILTER]`, `--audit-catalog` | Offline list or JSON. No device or profile access. |
| What is connected? | `--inventory` | Enumerates IDs, interfaces and usages. |
| Which controls respond? | `--read-controls PID [--via RECEIVER]` | Reads a catalog connection. For a supported pair, give the child PID first and the receiver PID after `--via`. |
| How often does Windows receive mouse reports? | `--test-polling PID` | Foreground measurement using the connected USB mouse, receiver or dock ID. Requires motion. Leaves settings alone. |
| Does a dedicated route work? | `--check-device PID` | Checks settings, bindings and macro references with writes blocked. |
| Will a draft encode? | `--check-drafts FILE` | Checks local data without opening a mouse. |
| What would an import change? | `--check-buttons PID [DB]`, `--check-profiles [DB]` | Previews without saving. |
| Do imported macros encode for onboard use? | `--check-macros [PATH...]` | Checks encoding without a device. A local-only macro can fail this check. Pass explicit samples to avoid reading the default Synapse store. |

**The corresponding `--import-*` commands modify the local library.** Test with isolated copies. Back up the [whole data folder](docs/guide.md#separate-device-libraries), including `devices/`, before a migration.

Exit the app from the tray before `--read-controls`, `--check-device`, `--status` or `--probe`. Closing the window can leave the hardware lock held. See [Diagnostics](docs/guide.md#diagnostics) for all options.

## Find the right layer

The app at the root owns the UI. Keep `import`, `runtime` and `wifi` independent of each other. They share `engine` and `base`. Only the app depends on egui. The [guide](docs/guide.md#building) lists the crates.

| Area | Start here |
| --- | --- |
| Entry points | `src/main.rs` handles startup and CLI flags. `src/audit.rs` reports compiled capabilities. |
| Catalog and layouts | `devices/catalog.tsv` uses hexadecimal IDs. `devices/layouts.json` keys models by decimal ID. Neither a layout nor a field in `devices/panels.json` grants hardware access. |
| Protocol data | Treat changes to `devices/onboard.tsv`, `devices/cooling.tsv` and `devices/leds.tsv` as protocol changes. Rebuild after editing compiled data. |
| Hardware | `crates/engine/src/catalog.rs` and `crates/engine/src/catalog/` implement shared controls. `crates/engine/src/routes.rs` and `crates/engine/src/device.rs` handle dedicated routes. `crates/engine/src/link.rs` handles USB reports. |
| Device identity | `crates/engine/src/catalog/units.rs` and `src/ui/units.rs` scope each unit's editor and worker. See `crates/engine/src/pairing/radio.rs` for shared receivers. |
| Bluetooth | Start with `crates/engine/src/catalog/ble.rs` and `ble/numbered.rs`. Scan paired devices on request. A numbered editor owns its notification stream. Dashboard refreshes can check its identity without opening a second subscription. |
| Desktop | Follow an action from `src/ui/` through `Job` and `Reply` in `crates/runtime/src/worker.rs` and back to `src/ui.rs`. Check `src/ui/automatic.rs` for edit-triggered writes. |
| Profiles | `crates/engine/src/model.rs` and `crates/engine/src/product.rs` hold saved data. `src/ui/switching.rs` and `crates/runtime/src/worker/profiles.rs` handle selection and activation. `crates/engine/src/catalog/onboard.rs` handles catalog storage. |
| Assignments | `crates/engine/src/bindings.rs` and `crates/engine/src/bindings/` encode actions and macros. See `crates/engine/src/game_keys/` for foreground mappings and `crates/engine/src/catalog/onboard/local.rs` for local playback. |
| Imports and files | `src/ui/imports/` handles selection and review. In `crates/import/src/synapse/`, see `sources.rs` for discovery and `vendors/` for other manufacturers' formats. `crates/base/src/storage.rs` provides file locks and checked replacement. |
| Lighting | `crates/engine/src/studio.rs` and `crates/engine/src/studio/` sample the timeline without I/O. `crates/engine/src/live_effects.rs` handles live device effects. |

## Localize desktop changes

- Use `tr("Settings")` for a label and `trf!("{0} · Slot {1}", name, slot)` for a complete phrase. Translate tooltips, empty states, errors, confirmations and tray items too. Add the exact English key and real translations to **every** `locales/*.json` file. For a single-language correction, edit only its value. Preserve numbered fields and line breaks.
- Translate at display time. Keep product names, user text, paths, action IDs and storage keys unchanged. Use `input_caption` for controls, `heading` with translated text for section titles and `product_heading` for models. Never match application logic against a translation.
- Keep worker diagnostics, logs and CLI output in English. Translate worker messages once with `notice` at the UI boundary. Test the complete formatted message in [messages.rs](src/i18n/messages.rs), including any user data.
- [Language selection](src/i18n.rs) is thread-local. Detect only when there is no saved preference. Save the initial choice, share it across device editors and pass it explicitly to menus on other threads. Check switching without restarting and persistence after restart.
- The build compares dictionaries. It cannot catch a label missing from all of them. Search [desktop.rs](src/ui/desktop.rs) for `dashboard_localizes` to see an offscreen test across `Language::ALL`. Assert a known translation and unchanged names such as `Save`. Check narrow layouts, display scaling and offline font coverage.

## Keep changes compatible

- **Check every affected model and transport.** Share fixes by capability. Derive device and profile names from the catalog and library. Keep general settings device-neutral.
- Keep matching [device file fixtures](docs/device-files.md) in sync with the compiled catalog. The app and site still use the catalog. The [public site](.github/workflows/pages.yml) follows the latest stable release, which can lag behind `main`.
- **Trace inputs and outputs separately.** The live mouse path maps left tilt to switch 52 in `crates/engine/src/catalog/buttons.rs`. Scroll left is output 104 in `crates/engine/src/bindings.rs`. Never derive either from the diagram order.
- For [desktop mappings](docs/legacy-usb.md), verify the factory event and whether the original action still reaches the application. If a binding follows a specific device, check its USB interface and HID collection. Test another keyboard, an identical mouse, a reconnect and an older saved link.
- Keep blocking I/O off the UI thread. Recheck the target, slot, layer and old values before writing. Discard stale replies after reconnects, profile changes or plate swaps.
- Validate lengths, echoed fields and firmware limits. Preserve unrelated register bits. Explain errors with `anyhow`, `ensure!` and `.context()`. Show failed reads as unknown and never write a fallback value.

### Feature disclosures and Welcome

- Share capability checks across device pages and Welcome. Reuse `FeatureDisclosure` in `src/ui/style.rs` where a label changes what users need to know. Identify the backend (device or app), platform limits, unofficial behavior and experimental status independently.
- Discovery lists features without enabling them. Test an eligible connection, a nearby unsupported variant and the disabled state. Keep operating system calls behind platform backends.

### Profiles, macros and imports

- Separate editor drafts, saved profiles, live overrides and onboard slots. Preview and refresh must leave hardware unchanged. Preserve confirmation for full writes and new onboard macro uploads. Respect the lighting opt-out.
- For [reconnects](docs/guide.md#what-happens-on-reconnect), restore only confirmed settings in their original scope. Check `src/ui/automatic/remember.rs` and `crates/engine/src/catalog/restore/scope.rs`. Test the same unit after restart, a different slot and a second unit of the same model. Keep saved polling rates, live receiver settings and measured report rates separate.
- Slot IDs and names can be reused. Verify macro metadata and events. Keep dedicated recovery in `crates/engine/src/device/flash.rs` separate from `crates/engine/src/catalog/onboard/macros.rs`. After [interrupted uploads](docs/guide.md#interrupted-onboard-writes), leave uncertain slots intact and report their IDs.
- `product::preference_key` uses section, title and label text. Preserve storage keys and serialized IDs across renames or migrate them and test older files. Use `storage::persist_checked` under the file lock to catch concurrent edits.
- Discover [installed macro libraries](docs/guide.md#supported-macro-sources) by path. Read contents only after selection. Treat files as untrusted data. Never launch a program, arm playback or write to hardware during import. Test installed libraries and exports for names, event order, delays, loops, profile references and repeated imports.
- Read profiles, macros and linked files from one consistent snapshot. Rebuild selected names and dependencies from that snapshot. Never transfer activation permissions with an imported profile.

### Local integrations

The primary window owns the [local API](docs/local-api.md). Keep it opt-in, read-only, authenticated and bound to IPv4 loopback. Publish verified values from scoped worker replies and use null for unknowns. Never poll devices for requests, log credentials or include private paths, serial numbers, persistent hardware identifiers, macros or drafts. Keep discovery, the [OpenAPI schema](docs/local-api.openapi.json) and tests consistent.

Keep [game lighting](docs/game-lighting.md) separate from the read-only API. Test session priority, origin checks, device opt-outs and restoration on disconnect. Run `python tools/check-chroma.py` after changing the host or [native client](integrations/chroma/README.md). Use isolated loopback listeners and simulated lamps.

[System audio](docs/system-audio.md) needs an explicit Start. Validate the speaker order and both endpoints before taking a route. Keep sound local and restore only settings the session still owns. Use generated channel signals and private test sinks. Never use a developer's live microphone, speakers or playback sessions for automated checks.

## Run the checks

For documentation alone, check links, examples and `git diff --check`. For app changes, use the Rust version pinned in [CI](.github/workflows/ci.yml) and the [platform prerequisites](docs/guide.md#building). From the repository root, fetch missing dependencies once with `cargo fetch --locked`.

Start with a focused test. Use `cargo test --locked -p unsynapsed` for UI or dictionary edits, `cargo test --locked -p unsynapsed-engine catalog::device_files` for the model fixtures or `cargo test --locked -p unsynapsed-runtime worker::preflight_tests` for write guards. Check that the filter ran the intended tests. Then check the whole workspace, including the normal app without test features.

```sh
cargo fmt --all -- --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline
cargo check --locked --offline --config profile.dev.package.unsynapsed.debug-assertions=false
```

- Only enable `test-support` in dev-dependencies. For hardware guards use `unsynapsed_engine::TEST_SUPPORT` (`crate::TEST_SUPPORT` inside the engine). Dependencies do not inherit the caller's `cfg(test)`.
- Add regression tests beside the fix. Use `crates/engine/src/simulation.rs` or a nearby mock to assert exact bytes. Cover malformed replies, lost acknowledgments and stale state. See `crates/runtime/src/worker/preflight_tests.rs` for examples that assert **zero writes** on rejection.
- Keep platform code behind `cfg`. Check affected platforms, window sizes and display scales. The desktop build works without the [optional Windows driver](drivers/windows/README.md).

## Prepare a pull request

- Keep the diff focused. Update user-facing docs and include a screenshot for visible UI changes.
- Say what changed and what remains unverified. Distinguish simulations, cross-compilation, native tests and physical results. For live tests, report the model, connection, OS, firmware if known, and restoration outcome.
- Remove serial numbers, personal paths, key assignments and recordings from shared logs and screenshots. Keep raw captures, vendor code, signing secrets and builds out of commits.
- The maintainer signs releases offline. Leave versions, tags and the public verification key alone unless asked to prepare a [release](docs/releasing.md).

## Release notes

Follow the [changelog guide](docs/changelog-agent.md) for the offline English notes bundled at build time. Keep device matching local and use the actual connection. GitHub release text is an optional preview during a manual update check. Never use it to select or verify a download.
