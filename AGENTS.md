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
- Keep blocking I/O off the UI thread. Recheck the target, slot, layer and old values before writing. Discard stale replies after reconnects, profile changes or plate swaps.
- Validate lengths, echoed fields and firmware limits. Preserve unrelated register bits. Explain errors with `anyhow`, `ensure!` and `.context()`. Show failed reads as unknown and never write a fallback value.

### Shared device UI

- Reuse existing shared UI components, cards, layouts and controls when adding or changing a feature. Keep rendering and interaction logic device-neutral and select availability by verified capabilities and the active connection, not by a single model or PID.
- Apply shared UI improvements to all eligible devices and transports, including verified software alternatives where native support is absent. Keep native and software backends independent; shared presentation does not grant hardware write support.
- Add device-specific UI only when a documented capability or interaction genuinely requires it. Preserve unrelated controls, localization, profile safety and loading/error states. Check representative native, software-only and unsupported devices with offscreen UI tests.

### Feature disclosures and Welcome

- For every new or materially changed feature, review whether a disclosure is needed. Reuse `FeatureDisclosure` in `src/ui/style.rs` rather than drawing independent badges or duplicating label logic. Ordinary stable features need no extra label unless the information is useful.
- Treat origin, backend, platform and maturity independently: `Unofficial` means functionality not officially offered by the manufacturer; `Native` means hardware/firmware-backed; `Software-based` means the application manages the feature and must remain running; `BETA` means experimental or insufficiently validated. Use only applicable labels. A software implementation is not automatically unofficial or beta.
- Use a platform qualifier only when the implementation is actually platform-limited and the qualifier adds useful information. Update availability and disclosures when platform support changes; do not imply untested support is stable.
- Keep device pages and the experimental feature inventory in `src/ui/welcome.rs` consistent with the same verified capability and platform checks. Include eligible experimental features automatically in Welcome discovery without enabling them or writing hardware. Do not list unsupported features.
- Avoid repeating a backend label on a child control when the parent card already communicates it; retain feature-specific maturity and origin labels where applicable. Welcome entries must remain understandable independently of device card headings.
- Keep the Welcome feature-label explanations accurate and localized. Test representative native, software, experimental and unsupported cases, including platform and connection differences. In the PR summary, state which disclosures apply or why none are needed.

### Profiles, macros and imports

- Separate editor drafts, saved profiles, live overrides and onboard slots. Preview and refresh must leave hardware unchanged. Preserve confirmation for full writes and new onboard macro uploads. Respect the lighting opt-out.
- For [reconnects](docs/guide.md#what-happens-on-reconnect), restore only confirmed settings in their original scope. Check `src/ui/automatic/remember.rs` and `crates/engine/src/catalog/restore/scope.rs`. Test the same unit after restart, a different slot and a second unit of the same model. Keep saved polling rates, live receiver settings and measured report rates separate.
- Slot IDs and names can be reused. Verify macro metadata and events. Keep dedicated recovery in `crates/engine/src/device/flash.rs` separate from `crates/engine/src/catalog/onboard/macros.rs`. After [interrupted uploads](docs/guide.md#interrupted-onboard-writes), leave uncertain slots intact and report their IDs.
- `product::preference_key` uses section, title and label text. Preserve storage keys and serialized IDs across renames or migrate them and test older files. Use `storage::persist_checked` under the file lock to catch concurrent edits.
- Discover [installed macro libraries](docs/guide.md#supported-macro-sources) by path. Read contents only after selection. Treat files as untrusted data. Never launch a program, arm playback or write to hardware during import. Test installed libraries and exports for names, event order, delays, loops, profile references and repeated imports.

## Maintain the local API

When adding or changing a device capability, inspect `src/local_api.rs`, the
snapshot publisher in `src/ui/units.rs`, and [the API contract](docs/local-api.md).
If the feature has useful, verified, non-sensitive machine-readable state,
include its API representation and tests in the same change, or explain why
it is not appropriate. Do not expose editor drafts as live hardware state.
Use existing scoped caches and worker replies; never add API-specific HID
polling or bypass capability, physical-unit, connection or profile checks.
Keep unknown values null, document freshness and units, and preserve v1
compatibility. Do not expose serials, paths, macros, tokens or personal data.
The API is opt-in, loopback-only, authenticated and read-only. Any future
write API requires separate explicit permissions and the normal worker safety
path, not direct hardware access. Update docs and tests for every API change.

Keep `/api/v1/capabilities` synchronized with the documented endpoint and field
contract. Treat PID/instance as session-local dashboard identifiers; reject
ambiguous lookups rather than guessing. Discovery must remain authenticated.

Keep `docs/local-api.openapi.json` and `/api/v1/openapi.json` synchronized with
actual routes, authentication, response types and nullable fields. Never include
credentials or personal data in the schema. Keep the discovery consistency test
passing when adding or removing endpoints.

Keep the local API lifecycle owned by the primary `ui::Window` and persist
configuration through the existing desktop preferences. Do not start separate
servers for device editors or add platform-specific API services. Never log or
return bearer tokens in API responses or diagnostics.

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

## Release-note tags

Optional leading tags on release-note bullets allow the application to highlight changes relevant to connected devices. Use lowercase kebab-case, for example `- [keyboards][high-polling-rate][bug-fix] Improved polling stability.` Categories, capabilities, connections and platforms are ANDed across groups and ORed within each group. Descriptive tags do not restrict matching. Use `[overall]` for general changes. Do not infer support from a tag: use existing catalog capabilities and connected endpoints. Unsupported or unknown tags must never hide release text. Do not send connected device information to release servers. Keep old untagged notes compatible with model-name matching. Update the shared tag parser when adding a new supported targeting tag. Connection types without reliable evidence must not produce a positive match.


## Release notes authoring

Follow [the changelog authoring guide](docs/changelog-agent.md) when preparing or revising release notes. Generate separate application JSON from verified changes; do not invent device support or test results. GitHub Markdown requires no targeting tags.

Use the [JSON schema](docs/changelog-schema.md) and [JSON template](docs/changelog-template.json) for application notes.
