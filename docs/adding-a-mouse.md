# Adding a mouse

A model describes the mouse. A route describes a USB connection to it. A wireless charging dock may report the same USB product ID with several different mice attached.

## Shared device controls

Four models also have a proposed [device file](device-files.md). Tests fail if it differs from the tables, so change both.

The [device catalog](../devices/catalog.tsv) separates identification from commands. One tab-separated row describes a connection ID. The [catalog loader](../crates/engine/src/catalog/table.rs) validates that table at startup. Rebuild after editing the source table. Modifying a table beside the executable cannot add a command.

The Razer [dashboard device index](https://apps.razer.com/synapse/dashboard/AvailableDevices.json) supplies model and variant IDs. Product names and families come from each available public middleware manifest, such as the [Naga V2 Pro manifest](https://apps.razer.com/synapse/products/167/mw/manifest.json). Public [lighting metadata](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_167_0.json) identifies the control interface and protocol family when available. The entry for 02A8 has no confirmed product name. The fixed Turret receivers (0904 and 0A21) route requests to their mouse and keyboard separately. Bluetooth ID 0A65 is shared and supports identification only. See the [catalog audit](catalog-audit.md) for conflicting metadata and coverage limits.

Cross-check individual protocol details against the [mouse](https://github.com/openrazer/openrazer/blob/master/driver/razermouse_driver.c), [keyboard](https://github.com/openrazer/openrazer/blob/master/driver/razerkbd_driver.c), [accessory](https://github.com/openrazer/openrazer/blob/master/driver/razeraccessory_driver.c), [Kraken](https://github.com/openrazer/openrazer/blob/master/driver/razerkraken_driver.c) and [common report](https://github.com/openrazer/openrazer/blob/master/driver/razerchromacommon.c) references and the [sensor limits](https://github.com/openrazer/openrazer/blob/master/daemon/openrazer_daemon/hardware/mouse.py). The registry holds hardware facts. Catalog lookups use data compiled into the executable and work offline. Manual [app update checks](guide.md#manual-updates) contact GitHub. [Device firmware checks](guide.md#device-firmware) contact Razer only on request.

| Column | Meaning |
| --- | --- |
| PID, Model | Hexadecimal connection ID and primary model ID. A connection can use Bluetooth, a network service or a different physical USB ID. Check `Product::connection_id()` before opening a device. |
| Variant, Family | Connection role and device category. Main marks the primary ID. Other marks IDs outside this dashboard snapshot. |
| Interface | USB HID interface number, or Linux and macOS / Windows numbers where they differ. A dash omits the generic HID interface. A custom transport can still provide controls. |
| MaxDPI, Control | For mice with a verified sensor format, the sensor limit and transaction byte. For brightness, E or S selects extended or standard reports, then a two-digit transaction byte and two-digit zone. |
| Polling, Battery | Polling uses TX, TX/maxHz for extended keyboards, or TX/maxHz/storeTX for extended mice. `PTX` selects the profile polling report for models listed in [polling.rs](../crates/engine/src/catalog/polling.rs). Battery uses a read-only transaction byte. |
| Chroma | Transaction byte for devices with a region-list protocol. The device must return a valid zone and current value. Quick effects require an advertised effect list. Power and charge indicators stay outside this editor. |
| Options | Comma-separated capabilities. `stages=TX`, `sleep=TX`, `threshold=TX`, `smart-dim`, `indicator=TX`, `led=E3F04`, `game`, `game-live`, `scroll`, `blade`, `logo`, `logo-inverted`, `argb`, `kraken`, `carol`, `valkyrie`, `profile-leds`, `receiver-leds` and `switches` select specific report encodings. Use a dash for none. |
| Name | Product label for search and display |

Start with identification only. Use `--check-catalog` to compare the local dashboard index, or pass a saved index file. Inspect one supported endpoint with `--read-controls 00A7`, substituting its connection ID. Verify GET replies on that model and connection before testing changes.

Where readback is available, recheck the original value before a confirmed write and verify the result. A failed verification requires a fresh read. For an acknowledgment-only command such as Stream Controller brightness, verify the device identity and firmware, state the lack of readback and report receipt separately. See [other device families](guide.md#other-device-families).

Only a validated mouse connection can use the [live mouse button protocol](../crates/engine/src/catalog/buttons.rs). It checks the inventory and demands matching live slot, layer and switch echoes twice. The primary click is protected. Never infer a physical switch number from the label order.

For persistent profiles, add a row to [the memory registry](../devices/onboard.tsv) for each new dashboard model. Use zero slots until you have evidence for the capacity, protocol, transaction and supported actions. Confirm the specific connection in [the profile transport](../crates/engine/src/catalog/onboard.rs) and cover read-only preview, activation, stale state and write verification with simulated reports. Test each assigned input and both supported layers. A new model must never inherit another device's slot layout from its artwork or name.

### Model layouts

The [layout registry](../devices/layouts.json) contains the navigation labels, input IDs, view groups and normalized positions from the corresponding Synapse product UI metadata. The primary PID is a **decimal** object key. Every connection for that product shares the same layout. Each button has a unique `id`, the original `input` identifier, a `label`, `side`, `enabled` flag and `view`. Repeat input IDs across panels need distinct IDs. Optional `x`, `y`, `w` and `h` describe the center and dimensions relative to the button group. The UI places unpositioned media keys in a separate row. No input record grants permission to send a report.

### Sensitivity

Use the primary model's **Performance → Sensitivity** field in [panels.json](../devices/panels.json) for the DPI limits, slider step, and optional numeric `input_step`. Record `xy` from the device's independent-axis capability. A plain slider omits `grid`. For a segmented slider, compare the device's interval boundaries with the `standard`, `compact` and `extended` rulers in [sensitivity.rs](../src/ui/sensitivity.rs). Devices with the same maximum DPI can use different scales.

Hardware commands still require a catalog entry for each transport. Before allowing a stage count change, verify the report length, active stage numbering, slot IDs, padding and readback on that model. Test unsupported connections and stale data too. The [stage driver](../crates/engine/src/catalog/stages.rs) distinguishes 38-byte tables from the variable-length format. A receiver needs its own entry even when the same model is supported over a cable. Check the compiled inventory with `UnSynapsed --audit-catalog` and verify that a Bluetooth ID or a shared receiver cannot inherit an unrelated write path.

### Other transports

[Numbered audio reports](../crates/engine/src/catalog/audio.rs) specify HID interface, report ID, packet length and checksum per product. Check all four fields before enabling a model. The short reports support a smaller payload than a mouse report. The `valkyrie` option requires an explicit BlackShark V3 X connection. It has a different battery scale and timeout range.

The `pwm-rpm` option enables port inventory and RPM reads on the PWM PC Fan Controller. Query only active channels. Fan programs run in a separate session. The `hanbo` option selects [unnumbered interrupt reports](../crates/engine/src/catalog/hanbo.rs) for monitoring, lighting and cooling controls. Check the model, previous settings and restoration path before adding a write.

[Receiver pairing](../crates/engine/src/pairing.rs) requires a compatible radio ID, confirmed notification descriptors and an empty slot. Add a receiver to the compatibility matrix only with product-specific evidence for discovery, scan results, binding and status readback. Test the failure paths with injected events. A feature-report acknowledgement alone cannot identify a nearby mouse.

[Wi-Fi lighting](../crates/wifi/src/wifi/mod.rs) uses a distinct product allowlist. New models need a verified identity exchange, read commands, range checks and confirmation after each write. Use a loopback fixture in tests. Never start a network search during USB discovery.

### Settings and hardware support

The [panel registry](../devices/panels.json) uses the same decimal model IDs. Every non-Help tab maps to a list of panels in display order. Each panel has a unique `title` and a list of `fields`. Each field needs a unique `label` in its panel and a `kind` of `toggle`, `choice` or `range`. A choice needs at least two distinct `options`. A range uses integer `min`, `max`, positive `step` and an optional `unit`. Leave a panel’s fields empty for information-only content. Use an empty tab array when only an input layout or an unavailable hardware view is known.

Only capture field names, choices and ranges that can be checked in the product view. Exclude simulated counts, personal values, executable bundles and images. Check the registry with `cargo test --locked -p unsynapsed-engine panels::` and exercise each connection with a simulated transport.

Keep the English registry strings stable. The [native editor](../src/ui/product_page/settings.rs) uses the section, panel title and field label to identify saved preferences. Renaming those keys requires a migration. [Translate](../locales/README.md) new headings, controls and choices when displaying them. Keep model names, key legends and input IDs intact. Check that changing the UI language leaves the selected value and stored preference unchanged.

Register hardware protocols separately in Rust and in the catalog. A field or model match alone cannot authorize a USB report. Some devices use different report types, such as the [Kraken lighting transport](../crates/engine/src/catalog/kraken.rs).

### Polling and power

Check the bundled receiver and each supported pairing separately. Synapse uses a high-speed master list for paired mice. For example, the Mouse Dock Pro and HyperPolling Wireless Dongle use `00:C0` and `00:40` on supported models, while HyperFlux uses ordinary polling. Check the product's rate lists and firmware threshold before adding a mouse to [the paired polling table](../crates/engine/src/catalog/polling.rs). Keep receiver lighting and mouse profile storage separate.

Check polling separately for each transport. Compare the product middleware's `isObm.yes.pollingRate` flag, high-speed transport flags and actual GET response. Profile polling uses commands `00:8E` and `00:0E` with a slot number and a divisor of 1,000 Hz. On multi-profile devices, the editor reads the slot via `05:84` before editing and checks it again before a write. The [polling switcher](../crates/engine/src/catalog/polling.rs) uses the live selector on high-speed devices. Other supported connections can store the new rate in the active profile. It rechecks the existing rate before a transition and tries to restore the desktop rate on stop or normal exit. Disconnecting or changing slots can prevent restoration.

The [power helpers](../crates/engine/src/catalog/power.rs) convert the Synapse threshold percentage to a raw byte by rounding up and convert back by truncating. Match the unit and grid to each product. The Atheris has a 3–10% threshold, while the Naga V2 Pro has a 5–100% threshold in 5% increments. Both Pro Click V2 models store profile timeouts in seconds. Check read and write transactions independently. The Naga V2 HyperSpeed reads its threshold on `1F` and writes on `FF`. Basilisk Ultimate live polling reads on `FF` and writes on `1F`.

### Embedded artwork and access

In [assets/devices](../assets/devices/README.md), a photo pack starts with the eight bytes `ORART001`, followed by records of little-endian u16 model ID, little-endian u32 PNG length and PNG data. `products.art` and `top.art` use the model ID directly. `sides.art` adds 4096 times the side view index.

- In `diagrams.json`, measure the image rectangle from the top center of the diagram. Store each connector as a start point, bend X coordinate and end point. Match it to the specific illustration in use.
- In `sides.json` and `paddles.json`, key each contour by image ID and physical input ID. Use 3–128 normalized points in clockwise screen order. Concave edges are supported. Neighboring switches should share an edge or leave a gap.
- In `keys.json`, each board records the width-to-height ratio and the shape index for each key. Key contours are relative to the key bounds. Group multiple actions on a shared physical dial or switch in `groups`.

The loader bounds all sizes and has no download path. Rebuild to include changes. Keep personal data and raw captures outside the repository.

On Linux, additional devices may require a udev rule. Inspect the actual control interface, then adapt a single rule from [the V3 rules](../devices/70-unsynapsed-local.rules) for that exact product and interface. Avoid granting unrestricted access to all Razer input devices.

## 1. Identify the interfaces

Run `UnSynapsed --inventory` on each connection separately. Record the product ID, interface number and HID usage for the control collection. Do not include device paths, serial numbers, usernames, key assignments or macro contents. An unfamiliar mouse appears in the inventory even when configuration is disabled.

Check the product manual and public protocol research for the exact hardware revision. Confirm feature report size, transaction IDs, the paired-device response, polling-rate encoding and supported commands. Do not assume every Razer device implements the same report format.

## 2. Add a definition

Start with [the V3 Pro definition](../devices/naga_v3_pro.rs). Add a sibling file and declare it in [model.rs](../crates/engine/src/model.rs). Register its connections in [routes.rs](../crates/engine/src/routes.rs).

- Give the model a stable lowercase file key and its actual maximum DPI. List the firmware button IDs, LED IDs and interchangeable plates. Leave unsupported features empty or disabled.
- Define a `Route` for each connection. Give each route a unique logical `id`, physical USB `pid`, interface, HID usage page and usage pair, label, rates and model reference. Verify the feature report length on each connection. The wired V3 uses interface 3 (usage 0001/0003) for control and interface 0 for pointer input. Set `connection` to `Connection::Cable`, `Connection::Receiver`, or `Connection::Dock { mouse: mouse_wireless_pid }`. For shared receivers use the dock's physical USB PID. A second mouse on the same dock needs a distinct logical ID.
- Add the route constants to `ROUTES`. Keep the default library stable when adding a route. The dashboard uses a verified paired route to find the mouse's cable entry. A connected USB receiver alone is insufficient.
- Use [named device commands](../crates/engine/src/link/commands.rs) for the shared mouse protocol and [typed button actions](../crates/engine/src/bindings.rs) for assignments. Preserve existing serialized IDs and test round trips against the device encoding. Add simulator cases for malformed and mismatched replies.
- Shared desktop files belong in `storage::directory()`. Resolve the library with `Library::path(model)`. New installations use one `library.json`, with catalog profiles grouped by model. The resolver preserves existing installations' older filenames.

A definition alone only works for compatible protocols. The current family uses 90-byte reports, a 0x1f mouse transaction, a 0xff dock transaction, standard direct polling, and a high-speed polling selector on the dock. A different family needs explicit code for any differences. Check [the transport](../crates/engine/src/link.rs), [the macOS backend](../crates/engine/src/mac.rs) and [the command layer](../crates/engine/src/device.rs). Update the Linux access rule for the specific control interface.

## 3. Verify without writing

Start with `--probe` and run `--check-device PID` for each dedicated route. The latter rejects writes at the transport boundary. For a dock, verify rejection when another model is connected or when pairing is ambiguous. Check that the receiver has a single awake matching slot. Test disconnected, sleeping and charging cases. Confirm the editor never sends writes while discovering a device.

Add synthetic replies to [the simulator](../crates/engine/src/simulation.rs). Include wrong product IDs, short replies and unsupported commands. Keep private captures outside the repository.

## 4. Validate a change

Use a device whose owner authorized testing and has a backup. Start with one reversible live value. Read the original, change it, read it twice, restore it and verify restoration. An acknowledgement alone cannot establish success. Track read, write and restoration results separately for each OS and connection. Keep untested features labeled.

Run formatting, tests and Clippy before sharing changes. Include the model, connection type, firmware version, supported controls and limitations in the change description. Avoid adding network services, downloaded runtime assets, telemetry or dependencies on Synapse.
