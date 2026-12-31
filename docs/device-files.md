# Device files (proposal)

The [four example files](../devices/models) collect a model’s capabilities and connection limits in one place. They are test fixtures. The app and website still use the existing catalog. Keep both representations in sync while evaluating the format.

Run `cargo test --locked -p unsynapsed-engine catalog::device_files` to compare the table rows, supported pairings, polling limits and connection-specific controls. The tests run without hardware.

The [Basilisk V3 Pro](../devices/models/basilisk-v3-pro.toml) illustrates why connections matter. Its cable and stock receiver support up to 1,000 Hz. An eligible dock can support 4,000 Hz or 8,000 Hz depending on firmware. Shared Rust code enforces additional limits, including the cap when two devices share a dock.

## Rules

- **Keep protocol code in Rust.** The file selects an implemented protocol and supplies values such as the mode number. It cannot define commands.
- **Validate each field.** Tests reject unknown fields, protocols and lights. Stored action identifiers must agree with the registry.
- **Use the source tree.** Editing a file next to an installed app has no effect.
- **Use one file per model.** The model ID identifies it across connections, regardless of the file name.

## Sections

| Section | Holds |
| --- | --- |
| Top | `format` version, `model` ID, `name` and `kind` |
| `[connections]` | `built_in`, `cable`, `receiver`, `dock`, `hyperflux` or `bluetooth`, see below |
| `[features]` | Mouse, keyboard and power controls that the device has |
| `[lighting]` | `chroma` for colors and effects, `brightness`, `logo`, `map` for individual LEDs or zones, `smart_dimming` for the active profile’s firmware setting and `windows_lighting` if Windows can take over. `layouts` are keyboard layout numbers. |
| `[memory]` | Onboard protocol, slot count and storable actions. `rz25` names the common Razer protocol. A `source` of `mw` refers to the Razer device manifests. |
| `[cooling]` | Laptop performance modes, power sources, fan speed control (`set_rpm`), CPU and GPU levels (`set_levels`), the extra CPU Boost level (`cpu_boost`) and reference fan speeds |
| `[quirks]` | Named exceptions that the code knows, such as the Max Fan switch of some Blades |
| `[[tests]]` | Who tried what, on which connection, and what happened |

IDs are hexadecimal text, as in the tables. The `transaction_id` identifies the endpoint for a Razer report. Features inherit their connection's ID unless they name another. The code sets fixed addresses for some features, such as Gaming Mode. Where Windows numbers interfaces differently, write `interface = { windows = 2, other = 1 }`.

`memory.transaction_id` is the base ID from [onboard.tsv](../devices/onboard.tsv). The [profile router](../crates/engine/src/catalog/onboard.rs) adds the receiver bit for wireless RZ25 keyboards. For example, the BlackWidow uses `00` on the cable and `80` through its receiver. The profile count includes the active slot. Each of the three examples with memory has four additional slots. Keep the action identifiers from the memory registry so capability comparisons stay exact.

## Connections

| Name | Meaning |
| --- | --- |
| `built_in` | A laptop's own keyboard and system controls |
| `cable`, `receiver` | The device's cable, and the receiver that comes with it |
| `dock` | Another Razer dock or receiver that the device can pair with. `through` lists their product IDs. |
| `hyperflux` | The HyperFlux V2 mat, which has other limits than the docks |
| `bluetooth` | Bluetooth |

Each entry names its connection ID. For USB controls, list the `interface`. For `dock` and `hyperflux`, the paired receiver supplies the interface.

Bluetooth entries use a separate `gatt` table. An ID alone means identification only. For example, `bluetooth = { id = "00AC", gatt = { battery = "known" } }` declares a Bluetooth battery reader. Add `sleep` and `low_battery_warning` only where the Bluetooth product module provides the corresponding power commands. Qualify them independently under `features.sleep` and `features.low_battery_warning`. For a profile 1 DPI table use `dpi_stages` and `features.dpi_stages`. A Bluetooth table has a separate readback and layout check. A test of that reader uses `connection = "bluetooth"` and `covers = ["features.battery"]`. For a built-in lighting effect, use `presets = "known"` in `gatt` and `lighting.presets` for that test. USB settings and test results never carry over to Bluetooth.

Use a single value when all supported connections share it, or supply separate values by connection. This applies to `status`, `protocol`, `max`, `lights` and `transaction_id`. For example, the Basilisk file uses `max = 30000` for DPI and `max = { dock = 4000 }` for fast polling. Profile polling takes no `max`. An omitted `transaction_id` inherits the connection’s ID.

Tests check for missing or unexpected connections. LED layouts, memory and cooling share device-wide values and can have separate statuses by connection.

Use `none` for a feature that a connection lacks. For example, the following entry lists support for Windows lighting only on the cable and stock receiver.

```toml
[lighting.windows_lighting]
status = { cable = "known", receiver = "known", dock = "none", hyperflux = "none" }
```

`newer_firmware` gives a higher polling rate `from` a firmware version of the device.

### Smart Dimming on a shared receiver ID

The original Basilisk V3 Pro uses `00AB` for both its stock receiver and its paired mouse radio. The catalog’s `smart-dim` entry on that ID describes a protocol. The [connection check](../crates/engine/src/catalog/smart_dimming.rs) decides where the command can run. In `[lighting.smart_dimming]`, list the exact eligible physical receivers in `through`. Each must also appear under the corresponding connection.

```toml
[lighting.smart_dimming]
status = { cable = "confirmed", receiver = "none", dock = "known", hyperflux = "none" }
through = ["00A4"]
```

The [owner’s standalone test](basilisk-v3-pro-smart-dimming.md) verified changes to the slot 1 setting and restoration over USB (`00AA`) and through Mouse Dock Pro (`00A4`). On USB, `confirmed` refers to the setting read back from the mouse. The owner saw physical dimming only through Mouse Dock Pro. The dock group stays `known` because this test covered only one physical receiver. The stock receiver, Mouse Dock V2 Pro, HyperPolling Wireless Dongle, HyperFlux and Bluetooth have no native Smart Dimming control on this model. Software motion rules are separate.

## Status

Record a status for every feature on each connection.

| Status | Evidence for this connection |
| --- | --- |
| `confirmed` | Someone observed the tested operation working. Check the app, OS and method in the record. |
| `known` | The tables or protocol code document support. A working change remains unverified. |
| `broken` | A comparable test failed. The existing implementation stays visible in the table comparison. |
| `guess` | An assumption. Excluded from the comparison's generated controls. |
| `none` | The connection lacks this feature. |

For `known`, the checked references are [catalog.tsv](../devices/catalog.tsv), [onboard.tsv](../devices/onboard.tsv), [leds.tsv](../devices/leds.tsv), [cooling.tsv](../devices/cooling.tsv) and the shared [pairing](../crates/engine/src/pairing.rs), [polling](../crates/engine/src/catalog/polling.rs), [power](../crates/engine/src/catalog/power.rs) and [Windows lighting](../crates/engine/src/catalog/dynamic_lighting.rs) rules. Cite the underlying evidence when adding a capability. A file alone never authorizes a hardware command.

A test record names the features it `covers`, the `connection`, the person (`by`), the `app`, its `os`, the `date`, and `how` they checked. Add the `firmware` version if you know it. Choose the `result` that describes the test.

- Use `works` when the tester saw the change or confirmed it by reading it back.
- Use `reads` for a read-only test. A successful read leaves writes unverified.
- Use `fails` when the operation failed.

A test with another app counts if that app does the same as this file says. If it did something else, say what in `differs`. The record is then a hint for the next person and doesn't change the status.

For a paired test, add the exact receiver ID, such as `through = "00A4"`. A group of receivers earns `confirmed` only after each passes. A failure on any member flags the group as `broken`. Each receiver uses its latest comparable result. A failure wins a tie on the same date. Direct tests omit `through`.

The [Lazer observations](https://github.com/dudedagger42/lazer) cover a live DPI change on the Basilisk receiver. They give no evidence for its stored slots or dock paths. On the Blade, [PR #8](https://github.com/remesis/UnSynapsed/pull/8) verified reading two lighting zones. [PR #9](https://github.com/remesis/UnSynapsed/pull/9) verified reading the Max fan override. Neither tested writes in UnSynapsed.

## What stays in shared tables

| Data | Why it isn't in the device file |
| --- | --- |
| LED positions (`leds.tsv`) | Generated numbers, up to 14 KB for one of these keyboards. Several models share maps. The file lists the layouts it has. |
| Key positions (`layouts.json`) | Generated, 11 to 16 KB per keyboard |
| Default assignments (`defaults.tsv`) | Shared by groups of models. Copying them out would turn 55 KB into about 260 KB. |
| Settings pages (`panels.json`) | Shared interface definitions |
| Fan curves (`fan-curves.tsv`) | None of these four devices has one |

The code finds these by model ID.
