# USB keyboard lighting

Use **Devices → Lighting** for whole-backlight effects. In **Studio**, select a connected keyboard and choose keys on its diagram. Stop playback to restore the previous effect and brightness. Studio checks for a matching keyboard layout and live frame support before sending colors.

On boards with a tall Enter key, select the punctuation key under its left edge separately. Click or drag over the visible key shapes, even after rotating the board. A selection box entirely inside a gap or a hollow light leaves it unselected.

On layout 4 of the [Huntsman Mini Analog](https://apps.razer.com/synapse/products/642/mw/lighting-manifests/DeviceManifest_642_0.json) and [Huntsman V3 HE Magnetic Mini 65%](https://apps.razer.com/synapse/products/740/mw/lighting-manifests/DeviceManifest_740_0.json), each keyboard's LED and key tables match its own layout 3. Studio uses those positions for the two ISO punctuation keys, Enter and the home row.

For Japanese layout 12 of the Mini Analog, Studio places the 65 matching keys at their positions on the [Huntsman Mini](https://apps.razer.com/synapse/products/599/mw/lighting-manifests/DeviceManifest_599_0.json). Each model keeps its own LED addresses. For example, the Mini Analog lights Yen on the first row and the Mini uses the last row.

On the [Huntsman Signature Edition](https://apps.razer.com/synapse/products/728/mw/lighting-manifests/DeviceManifest_728_0.json), click the volume wheel to select both lights around it. Layouts 9 and 12 share a drawing file with layout 3. Their actual key and LED tables differ and match the corresponding [Huntsman V3 Pro Tenkeyless](https://apps.razer.com/synapse/products/720/mw/lighting-manifests/DeviceManifest_720_0.json) tables. Studio uses those tables for the distinct key positions. The Signature Edition's Japanese drawing keeps Menu next to Fn.

| USB ID | Keyboard and Razer lighting definition | Rows × columns | Layouts | Transaction |
| --- | --- | --- | --- | --- |
| `021E` | [Ornata Chroma](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_542_0.json) | 6 × 22 | 18 | `3F` |
| `025D` | [Ornata V2](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_605_0.json) | 6 × 22 | 16 | `1F` |
| `025E` | [Cynosa V2](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_606_0.json) | 6 × 22 | 15 | `1F` |
| `02E3` | [Reclusa X Mini 65%](https://apps.razer.com/synapse/products/739/mw/lighting-manifests/DeviceManifest_739_0.json) | 5 × 16 | Whole backlight | `1F` |
| `02EA` | [Huntsman V3 HE Magnetic Tenkeyless 8KHz](https://apps.razer.com/synapse/products/746/mw/lighting-manifests/DeviceManifest_746_0.json) | 6 × 18 | 9 | `1F` |

The row and column counts describe the USB frame. A drawing may have extra space or several LEDs per key. Japanese layout 12 works with Studio on the base Ornata Chroma. On the Ornata V2, Studio keeps the Japanese layout for offline editing only. Its Media 4 and Yen keys at (0, 22) and (1, 14) have separate selections and input codes but claim the same LED (0, 21). You can still choose a whole-backlight effect in **Devices → Lighting**.

The [Ornata Chroma edition 128](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_542_128.json), [edition 129](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_542_129.json) and [Ornata V2 edition 128](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_605_128.json) maps independently identify layout 1. Other regional layouts need a matching base edition or their own verified map.

The Reclusa X Mini definition identifies product 739, but all nine embedded LED maps identify product 740. Its own selection diagram covers 68 positions on US layout 1. Studio keeps those positions for offline editing. The four navigation labels in the right column disagree with the device diagram, so those positions have no key assignments. Until an independent source confirms the addresses, live controls cover brightness and whole-backlight effects only.

## Keyboard brightness

Some keyboards expose both a live Chroma level and a separate backlight setting. On the BlackWidow Elite (`0228`), the live selector can acknowledge a change while still reporting full brightness. The keyboard brightness control uses `0F/84` and `0F/04` with the configured backlight transaction and region 5. This matches the [keyboard driver’s backlight selection](https://github.com/openrazer/openrazer/blob/master/driver/razerkbd_driver.c) and the separate brightness path in Synapse. UnSynapsed checks the active profile on multi-slot models. It uses this route only when there is a single matching zone. Additional regions keep their individual live controls.

After a keyboard acknowledges a profile backlight change, UnSynapsed retries delayed level or active-slot reads on the same connection. It checks the selected slot before and after reading the level. A different value or a change of profile interrupts verification. A fresh panel read can make controls available again, but it cannot confirm the earlier edit or cause the command to be resent.

## What Studio checks

- These five USB routes require a single RGB backlight, ID 5, with the expected dimensions in `0F/80`. Per-key playback also requires custom effect 8 in `0F/81`. Studio reads the current effect and level with `0F/82` and `0F/84` before taking control. These routes use live profile zero and do not save a frame to onboard memory.
- Synapse's `rzDevice25ChromaEffect` path on the first three models stages every row with `0F/03` before a six-byte `0F/02` activation. A failed row stops the transfer. The [OpenRGB keyboard definitions](https://github.com/CalcProgrammer1/OpenRGB/blob/68d357ca6d6ba8c088170236ca9dfc53f3c5a045/Controllers/RazerController/RazerDevices.cpp#L2300-L2426) independently identify their transactions and frame sizes. The Huntsman V3 HE uses `rzDevice25` with activation before the rows.
- Only the Ornata V2 among these five declares Windows Dynamic Lighting. Switching controllers requires one matching USB LampArray and a verified current owner. The app checks ownership again after the switch.

## Regional layouts and product editions

The Reclusa Mini 65% has separate definitions for its [cable](https://apps.razer.com/synapse/products/756/mw/lighting-manifests/DeviceManifest_756_0.json) and [original receiver](https://apps.razer.com/synapse/products/756/mw/lighting-manifests/DeviceManifest_757_0.json). These are `02F4` and `02F5` on interface 3. The app uses transactions `1F` and `9F` respectively. Both require base edition 0, a single 5 × 16 RGB backlight and a confirmed live custom effect before sending rows. Layouts 1, 3, 4, 6, 8, 9 and 12 qualify. Bluetooth and other receivers do not.

On ISO layouts 3, 4 and 6 the apostrophe has a visible selection at (2, 11) and a separate scan record at (2, 12). Both refer to LED (2, 11). Studio combines them. The same keyboard's Japanese layout confirms scan `28` at that physical address. All 68 visible ISO keys have distinct addresses. The position above Delete has no selection in any of the seven drawings and stays dark. The checker compares the referenced filenames and the complete numeric layout definitions. A changed external drawing needs a fresh visual check.

On Japanese layout 12 the base Ornata Chroma and BlackWidow Chroma V2 editions [0](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_545_0.json) and [129](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_545_129.json) list two positions for Enter. Only (3, 15) has a selectable shape and a key assignment, scan code `1C`. The upper half at (2, 14) has neither. Both use LED (3, 14). Studio combines them into one key on import. All 115 remaining visual and wire pairs, input assignments and regions match [BlackWidow Chroma layout 12](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_515_0.json), which omits the extra entry. The checker also verifies the drawing fingerprint. The four punctuation keys around Enter follow the rows of their scan codes. BlackWidow Chroma V2 still requires approval for [each picture](guide.md#send-one-picture-from-studio).

The Cynosa V2 ISO and Japanese drawings place the L-shaped Enter outline on a punctuation key. The selection boxes follow its `LedInputMap` and `LedMatrix` instead. Enter is scan code `1C` at row 3, column 14 across all its layouts. The punctuation key keeps its original scan code `2B` and LED at column 13.

The first two bytes of `00/86` identify the regional layout and product edition respectively. Synapse looks up `ledConfig_{edition}_{layout}`. UnSynapsed reuses a map only after comparing its visual cells, LED addresses and key assignments. For example, [Huntsman Mini edition 129](https://apps.razer.com/synapse/products/599/mw/lighting-manifests/DeviceManifest_599_129.json) adds layout 18. On the DeathStalker V2 Pro Tenkeyless, layout 5 is confirmed for edition 128 on both USB routes and edition 130 on receiver `0296` only.

Some BlackWidow Elite and V3 editions have fewer media LEDs. Their selectable keys and six 22-column reports stay the same. The app keeps saved selections intact and sends black at the unassigned positions for every frame, including games. These exceptions require a direct USB connection, a single RGB backlight on region 5 and confirmed live custom support.

| Keyboard | Edition | Layouts | Active media columns in row 0 |
| --- | --- | --- | --- |
| BlackWidow Elite `0228` | [128](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_552_128.json) | 2, 5, 8, 9, 11 | 19 |
| BlackWidow Elite `0228` | [129](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_552_129.json) | 2, 4, 5, 8, 9, 10, 11, 15, 16, 17, 18 | 19 |
| BlackWidow V3 `024E` | [128](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_590_128.json), [130](https://apps.razer.com/synapse/products/590/mw/lighting-manifests/DeviceManifest_590_130.json), [132](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_590_132.json), [133](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_590_133.json) | 1 | None |
| BlackWidow V3 `024E` | [129](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_590_129.json) | 1, 7, 8, 9, 11, 12, 19 | None |

The base Elite maps a single media selection to columns 18, 19 and 20. The base V3 has two hidden positions at 19 and 20 that receive whole-board colors. A change of edition during playback invalidates the [reduced map](../crates/engine/src/catalog/scenes/matrix/blackwidow.rs). The regular brightness control and its separate transaction stay unchanged.

V3 edition 131 layout 1 has different key assignments. Layout 5 of editions 129 and 134 identifies a different product. These layouts and conflicting Huntsman V2, DeathStalker V2 and Huntsman V3 Pro Mini maps keep whole-zone lighting available. The [simulated report tests](../crates/engine/src/catalog/scenes/mode_tests.rs) and [media checks](../crates/engine/src/catalog/scenes/mode_tests/blackwidow.rs) cover regional selection, row order, interrupted frames and restoration. Physical testing remains open.

The published definitions do not cover every possible combination of edition and region. For example, [Huntsman edition 130](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_551_130.json) defines layout 1 but leaves 15 regional definitions and their drawings empty. An empty record cannot establish a new layout or a different set of media LEDs. Existing regional checks stay in place where a specific edition has no separate table.
