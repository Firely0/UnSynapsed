# USB keyboard lighting

Use **Devices → Lighting** for whole-backlight effects. In **Studio**, select a connected keyboard and choose keys on its diagram. Stop playback to restore the previous effect and brightness. Studio checks for a matching keyboard layout and live frame support before sending colors.

| USB ID | Keyboard and Razer lighting definition | Rows × columns | Layouts | Transaction |
| --- | --- | --- | --- | --- |
| `021E` | [Ornata Chroma](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_542_0.json) | 6 × 22 | 17 | `3F` |
| `025D` | [Ornata V2](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_605_0.json) | 6 × 22 | 16 | `1F` |
| `025E` | [Cynosa V2](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_606_0.json) | 6 × 22 | 15 | `1F` |
| `02E3` | [Reclusa X Mini 65%](https://apps.razer.com/synapse/products/739/mw/lighting-manifests/DeviceManifest_739_0.json) | 5 × 16 | Whole backlight | `1F` |
| `02EA` | [Huntsman V3 HE Magnetic Tenkeyless 8KHz](https://apps.razer.com/synapse/products/746/mw/lighting-manifests/DeviceManifest_746_0.json) | 6 × 18 | 9 | `1F` |

The row and column counts describe the USB frame. A drawing may have extra space or several LEDs per key. Japanese layout 12 on each Ornata maps both visual cells (2, 14) and (3, 15) to LED (3, 14). The V2 also maps (0, 22) and (1, 14) to LED (0, 21), with different input codes. Those layouts keep whole-backlight effects only. The [Ornata Chroma edition 128](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_542_128.json), [edition 129](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_542_129.json) and [Ornata V2 edition 128](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_605_128.json) maps independently identify layout 1. Other regional layouts need a matching base edition or their own verified map.

The Reclusa X Mini definition identifies product 739, but all nine embedded LED maps identify product 740. Until an independent source confirms the addresses, this model keeps brightness and whole-backlight effects only.

## Keyboard brightness

Some keyboards expose both a live Chroma level and a separate backlight setting. On the BlackWidow Elite (`0228`), the live selector can acknowledge a change while still reporting full brightness. The keyboard brightness control uses `0F/84` and `0F/04` with the configured backlight transaction and region 5. This matches the [keyboard driver’s backlight selection](https://github.com/openrazer/openrazer/blob/master/driver/razerkbd_driver.c) and the separate brightness path in Synapse. UnSynapsed checks the active profile on multi-slot models. It uses this route only when there is a single matching zone. Additional regions keep their individual live controls.

After a keyboard acknowledges a profile backlight change, UnSynapsed retries delayed level or active-slot reads on the same connection. It checks the selected slot before and after reading the level. A different value or a change of profile interrupts verification. A fresh panel read can make controls available again, but it cannot confirm the earlier edit or cause the command to be resent.

## What Studio checks

- These five USB routes require a single RGB backlight, ID 5, with the expected dimensions in `0F/80`. Per-key playback also requires custom effect 8 in `0F/81`. Studio reads the current effect and level with `0F/82` and `0F/84` before taking control. These routes use live profile zero and do not save a frame to onboard memory.
- Synapse's `rzDevice25ChromaEffect` path on the first three models stages every row with `0F/03` before a six-byte `0F/02` activation. A failed row stops the transfer. The [OpenRGB keyboard definitions](https://github.com/CalcProgrammer1/OpenRGB/blob/68d357ca6d6ba8c088170236ca9dfc53f3c5a045/Controllers/RazerController/RazerDevices.cpp#L2300-L2426) independently identify their transactions and frame sizes. The Huntsman V3 HE uses `rzDevice25` with activation before the rows.
- Only the Ornata V2 among these five declares Windows Dynamic Lighting. Switching controllers requires one matching USB LampArray and a verified current owner. The app checks ownership again after the switch.

## Regional layouts and product editions

The Cynosa V2 ISO and Japanese drawings place the L-shaped Enter outline on a punctuation key. The selection boxes follow its `LedInputMap` and `LedMatrix` instead. Enter is scan code `1C` at row 3, column 14 across all its layouts. The punctuation key keeps its original scan code `2B` and LED at column 13.

The first two bytes of `00/86` identify the regional layout and product edition respectively. Synapse looks up `ledConfig_{edition}_{layout}`. UnSynapsed reuses a map only after comparing its visual cells, LED addresses and key assignments. For example, [Huntsman Mini edition 129](https://apps.razer.com/synapse/products/599/mw/lighting-manifests/DeviceManifest_599_129.json) adds layout 18. On the DeathStalker V2 Pro Tenkeyless, layout 5 is confirmed for edition 128 on both USB routes and edition 130 on receiver `0296` only.

Some BlackWidow Elite, BlackWidow V3, Huntsman V2, DeathStalker V2 and Huntsman V3 Pro Mini editions disagree on physical addresses or key assignments. Studio keeps whole-zone lighting available when the exact map cannot be verified. The [simulated report tests](../crates/engine/src/catalog/scenes/mode_tests.rs) check these cases, row order, interrupted frames, key selection and restoration. Physical testing remains open.
