# Device compatibility

Search for a model in **UnSynapsed → Devices & Modules** and choose the connection you use. Open **Overview** for its available controls. For a local search from the extracted app folder, replace `MODEL` with part of the product name or a hexadecimal connection ID.

- Windows PowerShell · `.\UnSynapsed.exe --catalog "MODEL" | Out-String`
- Linux and macOS · `./UnSynapsed --catalog "MODEL"`

| What you see | What it means |
| --- | --- |
| Local profile field | Saves a preference on your computer. It may have no hardware command. |
| Hardware control | The app implements a command on that connection. Availability depends on the operating system, firmware and live device response. |
| Physically tested | A specific operation was checked on a real device. See [hardware checks and limits](guide.md#validation-and-limits) for tested combinations. |

## Coverage

Open **Overview** to see how many assignments the selected connection can run. A button can have both a device mapping and a Linked Games action, so these counts can overlap. Local playback needs UnSynapsed running. Linked Games also needs a matching active profile and the right input permissions. An offline edit changes the saved profile and takes effect only when applied through a supported connection.

The JSON inventory lists these counts under `assignment_support` for generic editors. `pc_connections` lists matching PC connections for Bluetooth, console and display entries. For example, the OLED receiver can have its own controls even while the headset plays audio over Bluetooth. A Bluetooth profile selector can activate a stored slot without supporting assignment writes.

The December 2026 Synapse dashboard lists 336 models. On Windows and Linux, **332 models have a setting write or pairing path**. Three more have separate actions. The Wireless Control Pod can enter pairing or Audio mode, the PWM PC Fan Controller can start or restore a fan program and the Seiren Emote can drive its display. Select the [separate USB audio connection](usb-audio.md#seiren-emote) for the microphone. Product 02A8 has identification metadata only.

Run `UnSynapsed --audit-catalog` for an offline JSON inventory. It opens neither hardware nor personal profiles. Check `platform` and the exact connection under `models`. The 336 models have 489 unambiguous connections. In the Windows and Linux inventories, 404 expose a write or pairing command, 11 offer readings or separate actions only and 74 have no hardware path. A connection still needs the right firmware, permissions and a matching response from the device.

The [catalog](../devices/catalog.tsv) has a further 178 entries, including four shared or generic IDs. These include [classic keyboards and mice](legacy-usb.md), [USB audio devices](usb-audio.md), [controllers](controller-input.md) and [case lighting](case-lighting.md). Local assignments, operating system volume controls and input tests are separate from firmware support.

`writable` counts setting writes and pairing. `read_only` lists individual readings and may coexist with writes. `separate_actions` lists other operations, including mode changes and fan sessions. `acknowledgment_only` flags writes without a value readback. `models_with_commands_including_sessions` also counts models whose only commands are separate actions. `shared_ids` lists ambiguous identifiers. Check live availability before editing.

On [controller connections](controller-input.md#check-the-controller-connection), `unavailable_fields` lists model settings excluded from this connection. For example, the Raiju receiver omits the sleep timer. A console ID can offer an `input_test` while all the PC fields stay unavailable.

`chroma_game_candidate` identifies a direct [game lighting](guide.md#game-lighting) route. The device must still expose usable lighting zones. `chroma_link_stream` identifies a separate option on Aether lights and the Seiren Emote display. The user has to start a stream and enable Chroma Link for that session.

On Linux, `pipewire_app_audio` lists the [temporary playback and microphone routes](controls.md#linux-audio-for-other-apps) offered on that connection. Windows and macOS list candidates for [installed stereo cables](controls.md#app-audio-and-voice-calls) in `installed_cable_app_audio`. Both fields are arrays on dashboard and historical connections. Availability depends on the local audio devices. The inventory never looks for cables, checks active clients or starts a session.

Connections named in the legacy SDK also report `chroma_model_guid` and `chroma_model_route`. A GUID can cover several revisions or transports. Only `candidate` can count toward that address after the desktop matches an eligible unit. A `preset-only` connection has a manually reviewed effect command without the readback needed for temporary game ownership. `unavailable` has no confirmed game route. A device with no GUID can still receive ordinary game colors through its device class.

The original Basilisk V3 Pro has a separate `experimental_smart_dimming` field. The `usb-configuration` route (`00AA`) can save the setting, although no visible dimming was observed over USB. The `dock` route (`00AB`) requires the exact `receiver` in the audit, [Mouse Dock Pro 00A4](basilisk-v3-pro-smart-dimming.md). A standalone receiver cannot use that route. Other connections and older inventories can omit the field.

For [Snap Tap](guide.md#snap-tap), check `snap_tap` on the exact connection. `firmware` means the app can read and edit a device table if the installed firmware supports it. `software` means reviewed pairs work while a linked game has focus. Linux uses a local X11 session or [verified Wayland input](guide.md#wayland-input-setup) on the selected USB keyboard. The Linux inventory sets `wayland_usb_game_input` to `true` on connections compiled for focused USB input. The app still needs a compatible focus provider, input permissions and a matching physical switch. Missing or false means the catalog cannot advertise that route for this release. The top-level `legacy_software_snap_tap` list covers older connection IDs from `--catalog` outside the dashboard counts. An explicit `null` means that connection has no compiled Snap Tap backend. Older releases may omit both fields; this does not establish support or lack of support. These fields describe compiled capabilities, not live device readings or successful hardware tests.

The `additional_connections` list covers historical and ambiguous IDs separately. Its `desktop_inputs` are local profile triggers, `system_audio` uses the operating system mixer and `input_test` indicates a controller test without an editor. You can use `has_controls` to match the **With controls** filter. A dashboard connection can also list separate USB components under `component_ids`. These are search references only.

### Additional USB functions

A USB device can have several IDs. Search for any of the following in the app or on the catalog site. The result points to the connection with controls. The app never redirects a command to another ID or marks a device online based on a component. Use `--inventory` to see which IDs the operating system exposes.

| Product | Component IDs | ID required for controls |
| --- | --- | --- |
| [Ripsaw HD](https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS-7/MS-7A38/C8AF69BCB282/UBUNTU-22.04/5.15.0-27-GENERIC/X86_64/C4F91167BB) | `0D01` capture, `0D02` audio | `0D03` |
| [Base Station V2 Chroma](https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS-7/MS-7C37/467F0880C45E/DEBIAN-11-UPDATES/5.18.0-4-AMD64/X86_64/611D7B9001) | `48F0` secondary HID | `0F20` |
| [Thunderbolt 4 Dock](https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Notebook/Razer/Blade/Blade 15 Base Model - RZ09-0410/83602EE35FAE/UBUNTU-20.04/5.13.0-28-GENERIC/X86_64/97C6DED28D) | `0F2F`, `0F30` hubs and `122E` billboard. The [Mercury edition](https://github.com/openrazer/openrazer/issues/2327) also has these IDs. | `0F21` on Chroma |
| [Thunderbolt 5 Dock Chroma](https://github.com/openrazer/openrazer/issues/2631) | `0F53` billboard | `0F52` |
| [Monitor Stand Chroma](https://github.com/openrazer/openrazer/issues/2648) | `0F69` billboard | `0F59` |

The original [Ripsaw](https://github.com/openrazer/openrazer/issues/156) (`0D00`) and the [Unify Dongle](https://github.com/openrazer/openrazer/issues/2135) (`00FD`) have identification only. The generic dongle ID alone cannot identify or pair a mouse or keyboard. The original Ripsaw needs its own capture software.

Three more USB connections support identification only.

- Synapse 2 device records 3840 and 3841 identify the Lenovo ideacentre Y900 RE (`0F00`) and Y27g RE (`0F01`). [Razer lists one ChromaLink channel for each](https://developer.razer.com/works-with-chroma/razer-chroma-led-profiles/). That channel describes a color target. It does not specify the USB command to change it. The monitor is separate from the Raptor display controls.
- The OSVR HDK (`0B00`) can appear as a [USB serial device](https://browse.dgit.debian.org/xr-hardware.git/tree/70-xrhardware.rules). UnSynapsed leaves tracking and display control to the VR software.

### Kraken Kitty Edition lighting

The original Kraken Kitty Edition has [two USB functions](<https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/Gigabyte%20Technology/B450/B450%20AORUS%20PRO/EB66C985D70B/MANJARO-21.3.7/5.15.60-1-MANJARO/X86_64/37695EB7E5>). The audio controls and Cosplay mode use `0521`. For live effects or Studio, choose **Kraken Kitty Edition (Chroma Control)**, `0F19`. The app addresses each controller independently. With more than one headset attached, select the intended unit. A shared product name cannot identify the matching audio interface.

- Razer’s [HID class package](https://www.catalog.update.microsoft.com/ScopedViewInline.aspx?updateid=707093fe-5377-4fc2-9d9f-381293199543) lists `0F19` on interface 1. Synapse product 1313 selects a separate Chroma interface, product 3865, and opens the 2.5 protocol there. The Thunderbolt 4 Dock Chroma (`0F21`) uses a different route.
- The [USB collection](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerControllerDetect.cpp) and [lighting map](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerDevices.cpp) identify usage `01:03`, transaction `1F` and one row of four lights. The [extended frame format](https://github.com/openrazer/openrazer/blob/master/driver/razeraccessory_driver.c) uses the live all-regions selector, a 12-byte custom effect request and a 17-byte row. Studio displays the four lights in device order.
- Require one live RGB logo or backlight and intersect its reported effects with the [known firmware effects](https://github.com/openrazer/openrazer/issues/1520#issuecomment-859336911). A two-cell logo matching the Synapse 3 `PID0f19` logo template can use quick effects only. A second region, another matrix size or an unreadable current mode prevents takeover. [Simulated checks](../crates/engine/src/catalog/scenes/matrix/legacy.rs) cover layout changes and restoration. Physical verification is still open.
- The display and idle rules reuse the original switch definitions on `0F19` with a separate profile. They require one live zone and verify the original dimensions before changing or restoring its level. The audio editor never forwards a rule to another USB device.

## Onboard profiles

The [memory registry](../devices/onboard.tsv) covers every dashboard model. The [guide](guide.md#storing-profiles-on-the-device) explains how to review, save and switch profiles. The following counts describe implemented routes. Physical testing of standalone switching was limited to the Naga V3 Pro through the Mouse Dock V2 Pro.

| Device family | One slot | Multiple slots |
| --- | ---: | ---: |
| Mouse | 34 | 33 |
| Keyboard | 1 | 39 |
| Keypad | 0 | 1 |
| Gamepad | 0 | 8 |
| **Total** | **35** | **81** |

For controllers with `onboard.reported_slots_only`, the slot count is an upper bound. Saving and activation require an ID from the connected controller.

On BlackWidow Elite (0228) and DeathStalker V2 (0295), the USB mode query can return one byte. Synapse products 552 and 661 (modules 2592 and 6737) check the mode and send two bytes when switching modes. Onboard review and temporary media controls on direct USB accept only normal (0) or driver (3) with a missing or zero parameter. A change in reply length invalidates the review or temporary session and prevents a restore on the changed route. Studio keeps the exact reply for the session and leaves the mode unchanged.

BlackWidow V4 Pro (028D) reports capacity (`05/8A`), occupied count (`05/80`) and an ID list with its own length (`05/81`). Product 653's Synapse middleware reads the advertised list and uses only its occupied prefix. Tests simulate a padded list shorter than capacity, verify the entire reply twice and reject empty, ambiguous or changing directories. These are simulated replies, with no physical capture of the reported count error.

Of the 81 multi-slot models, 56 expose programmable navigation and 79 advertise a physical switching mechanism. These groups overlap. In `onboard.navigation`, U/D means cycle up/down, N/P means next/previous and S means a specific slot. A dash means no verified programmable navigation. `profile_route` identifies how a connection accesses storage. Bluetooth supports reading slots on 12 connections and choosing an existing slot on four. A supported dock can address its paired mouse. The catalog identifies 76 models with onboard macro storage, subject to action, size and connection limits.

The RZ25 memory report (`06/8E`, 14 bytes) gives a 16-bit ID limit, then 32-bit total, available and recyclable byte counts, all big-endian. The OLED variant (`02B3`) inherits this reader from the shared RZ25 controller. The read-only check uses each confirmed USB or receiver transaction, including the dedicated mouse route. Only a complete, consistent report shows recyclable space. Allocations use available space alone and reserve a 256-byte header plus whole 256-byte pages. Tests simulate the counters, an invalid tail, changed inventory, missing macros and both mapping layers. No compaction or formatting command is issued. Recovery of deleted space on physical devices remains unverified.

The remaining 220 models have no enabled general profile route. The [Reclusa X Mini 65%](https://dl.razer.com/master-guides/RazerSynapse4/RECLUSAXMINI65-00000739-en.pdf#page=13) (`02E3`) uses fixed device settings and local profiles. Its device page explicitly disables onboard profile storage. The dashboard lists `02A8` without enough information to select a hardware protocol. Equalizer presets alone do not qualify as device profiles.

### Reconnecting a device

The Windows inventory lists [settings that can resume](guide.md#what-happens-on-reconnect) through the shared catalog editor on 389 connections across 300 models. Of those, 382 connections on 299 models have at least one profile-specific setting. The dedicated mouse and dock editors handle their own settings. A listed control still needs a verified edit on this computer and a compatible device reading.

| Inventory field | What it means |
| --- | --- |
| `profile_restore` | Settings the app checks when a profile becomes active or the device reconnects. |
| `device_restore` | Settings shared across profiles on this computer. The app checks them only on reconnect. |
| `firmware_profiles` | The controller supplies the active slot on reconnect. |
| `firmware_settings` | Settings the app reads from the device on arrival. `device_sleep_timer` identifies models with a firmware-managed sleep timer. |
| `headset_restore` | The audio subset for older catalog readers, covering 50 connections across 38 headset and earbud models. |
| `headset_presence` | The receiver can report a wireless reconnect. This is available on 34 connections. |

### Onboard assignments

Across 115 models in the shared editor, `stored_input_ids` lists 4,262 individually addressed inputs. A mapped input can still reject a particular function, layer or macro. The audit classifies another 92 controls on 27 models in `special_inputs`.

| Controls | Count | Behavior |
| --- | ---: | --- |
| Command dial directions | 4 | Models 028D and 02C4 store a paired preset per profile. See `paired_dial` for available modes. |
| Wheel directions | 50 | Local playback on 25 keyboards. If both scroll and volume reports are available, the first turn identifies the source. Five models reverse the volume mapping. |
| Special keys | 17 | Local playback uses device-specific key reports. Media controls also check for the original consumer action. |
| Thumbstick directions | 12 | Model 02EB can temporarily switch from analog input to 4-way or 8-way digital reporting for replacement. |
| Reserved controls | 9 | Battery, connection, Fn and Xbox controls retain their device behavior. |

The last four groups remain in `excluded_inputs` because they cannot store separate onboard assignments. The four dial directions use paired presets. Of the remaining 88, 79 have local playback and nine are reserved.

## Local controls

The compiled audit groups `local_playback` by connection for dashboard products. The table also includes two [legacy Switchblade devices](switchblade.md) from `--catalog`. Count a layout ID once per model, even when both USB and a receiver support it. Windows, Linux and macOS share the following local playback assignments, including the controls above.

| Inputs | Count |
| --- | ---: |
| Special keys and buttons on 28 models | 102 |
| Keyboard wheel directions | 54 |
| Thumbstick directions on three keypads | 36 |
| Older keypad buttons and wheel directions | 48 |
| Number pad buttons on two older mice | 19 |
| Cooling pad short presses | 2 |
| Wireless Control Pod gestures | 6 |
| Switchblade dynamic keys on two legacy devices | 20 |
| **Total** | **287 on 52 models** |

The connection field `windows_filter_inputs` lists the controls that require a per-device filter to suppress their original Windows action. It covers 145 controls on 31 models. The other 142 Windows controls use a separate signal or device mode. These counts describe code paths. They do not indicate that a filter is installed. See [Windows input support](guide.md#windows-input-support) for availability and testing.

[Local playback](guide.md#local-playback) starts on Save for the selected control. Automatic playback checks the saved action and device access before starting. Some inputs require temporary device modes or a compatible filter. Thumbstick and pod defaults are handled as a group. The manual test remains available to check for unwanted native actions. Coverage uses simulated inputs and still needs physical validation.

`report4_codes` lists device key codes for input events. They are unrelated to slot addresses. `onboard_tuning` lists additional settings available in the profile review, including compatible thumbstick assignment, orientation and switch response presets. `keymap_selection` identifies a connection that supports listing and switching existing [keypad keymaps](guide.md#keypad-keymaps).

Local keymap indication uses live selector 0 only. The USB Tartarus V2 (`022B`) reads and verifies LEDs 12–14 independently. The USB Tartarus Pro (`0244`) must advertise region 11 and return a reproducible effect on that selector. Stored effects and custom frames are left alone. The newer keypad (`02EB`) has a separate map protocol.

The controller editor also handles per-side deadzone, clutch, circularity and trigger settings where available. Seven models have both analog and digital triggers. Ten audio models expose device-specific button, roller or dial functions on 19 connections. These firmware controls do not require a local playback session.

## Products by family on Windows

| Family | Models | Write or pair | Separate actions only | No hardware path |
| --- | ---: | ---: | ---: | ---: |
| Mouse | 77 | 77 | 0 | 0 |
| Keyboard | 70 | 70 | 0 | 0 |
| Audio | 47 | 47 | 0 | 0 |
| Laptop | 41 | 41 | 0 | 0 |
| Accessory | 20 | 19 | 1 | 0 |
| Speaker | 13 | 13 | 0 | 0 |
| Mouse mat | 8 | 8 | 0 | 0 |
| Gamepad | 8 | 8 | 0 | 0 |
| Microphone | 7 | 6 | 1 | 0 |
| Camera | 7 | 7 | 0 | 0 |
| Earbuds | 5 | 5 | 0 | 0 |
| Keypad | 3 | 3 | 0 | 0 |
| Iot strip | 3 | 3 | 0 | 0 |
| Case | 3 | 3 | 0 | 0 |
| Chair | 3 | 3 | 0 | 0 |
| Iot lamp | 2 | 2 | 0 | 0 |
| Stream controller | 2 | 2 | 0 | 0 |
| Monitor | 2 | 2 | 0 | 0 |
| eGPU | 2 | 2 | 0 | 0 |
| Argb controller | 2 | 2 | 0 | 0 |
| Other | 1 | 0 | 0 | 1 |
| Hue | 1 | 1 | 0 | 0 |
| Mainboard | 1 | 1 | 0 | 0 |
| Iot key light | 1 | 1 | 0 | 0 |
| Iot bulb | 1 | 1 | 0 | 0 |
| Mixer | 1 | 1 | 0 | 0 |
| Audio earphones | 1 | 1 | 0 | 0 |
| Game capture card | 1 | 1 | 0 | 0 |
| Liquid controller | 1 | 1 | 0 | 0 |
| Fan controller | 1 | 0 | 1 | 0 |
| Arcade controller | 1 | 1 | 0 | 0 |
| **Total** | **336** | **332** | **3** | **1** |

## What was checked

- The [Mac dashboard index](https://apps-mac.razer.com/synapse/dashboard/AvailableDevices.json) lists 33 primary product IDs, all present in the catalog. The [Synapse for Mac installer](https://www.razer.com/synapse-4-mac) 4.4.25, SHA-256 `51f6f67e88698c7852196f2e5840a4e0c0284df17e935f60bb7d6a24728085cd`, contains AppEngine 4.4.25.194. Its macOS configuration sets the [Electron data directory](https://www.electronjs.org/docs/latest/api/app#appgetpathname) under the current user's Application Support folder and loads the `apps-mac.razer.com` origin. The [dashboard](https://apps-mac.razer.com/synapse/dashboard/static/js/4127.8aa6713a.chunk.js) uses a GUID-keyed macro store and the [macro editor](https://apps-mac.razer.com/synapse/macro/static/js/main.34c8ed06.js) reads account-specific nodes. Static inspection and synthetic database tests cover this layout. A live Mac installation and physical controls remain separate checks.
- Checked the USB routing keys in all 335 available middleware modules. They combine vendor, product and device container. The desktop app groups physical interfaces using Windows containers, Linux USB parents or macOS USB registry entries. Tests cover repeated interface records, two devices with a common ID, disconnects and stale requests. These checks do not establish physical compatibility for every model.
- Ornata Chroma (021E), BlackWidow Lite (0235), BlackWidow Essential (0237) and Cynosa V2 (025E) use interface 2 on Windows and retain interface 1 on Linux and macOS. Each Synapse device manifest specifies `claimInterface: 2` for `rzDevice25`. The Ornata and Cynosa lighting manifests independently specify the same interface.
- Compared all 485 dashboard connection IDs to the catalog. Cross-checked the 335 available device pages and middleware manifests against local input layouts, panel fields, controls and art. Product 02A8 lacks source metadata, a usable page, a protocol and artwork. It stays identification-only.
- Checked [battery reads](../crates/engine/src/catalog/battery.rs) against Synapse products 117/2594 and 574/2595 (Turret), 716 (BlackWidow V4 Low-profile HyperSpeed) and 717 (Joro). Simulations cover USB IDs 0075, 0A22, 023E, 0A23 and 02CC and keyboard receiver IDs 02C9 and 02DA. Both charging status and level must echo battery selector zero. For the fixed Turret receivers, [peripheral routing](../crates/engine/src/pairing/turret.rs) follows the two edition-specific Mika tables on interface zero. Receiver 0904 addresses 0075 and 023E, and 0A21 addresses 0A22 and 0A23. The mouse uses transaction IDs 0–30. The keyboard sets the high nibble to F. Each editor requires its own valid edition reply (`00/86`) and rechecks it before a write. Simulations cover stale replies, separate battery levels and timers, sleeping peers and USB cable priority. Physical radio testing is still needed.
- Verified the four-byte firmware query (`00/87`) for Mouse Dock Chroma (007E), both Turret keyboards (023E, 0A23), Firefly V2 (0C04), Charging Pad Chroma (0F26), Monitor Stand Chroma (0F59), Handheld Dock Chroma (0F5C) and Base Station V3 Chroma (0F6A). Each device's USB middleware calls `getExtendedFirmwareVersion`. The check requires a direct connection.
- [Freyja](https://apps.razer.com/synapse/products/3909/mw/main.8fa89726bde463da34f0.js) and [Soma Sensa HD Haptics](https://apps.razer.com/synapse/products/3949/mw/main.bdf56676ed0e91298a34.js) assign the same product and receiver ID (`0F45` and `0F6D` respectively), USB interface 0 and separate Bluetooth IDs. Their Synapse firmware checks use receiver `00/93` before seat `00/87`. The power check uses the device edition reply (`00/86`). [Simulated USB tests](../crates/engine/src/catalog/firmware/seat.rs) require an intact receiver version and check the edition before addressing the seat. A rejected edition leaves only the receiver reading. Neither Bluetooth nor Soma Pro inherits these commands.
- [Ripsaw HD](https://apps.razer.com/synapse/products/3331/mw/rzDeviceKateT2.3469b74f9a04a259da6e.js) uses 17-byte feature report `5A`. Firmware query `16` (hex) returns four character codes at offsets 6–9. Monitor levels use a separate query (`0B`). Simulations require four ASCII digits and a complete response from the control interface (`0D03`), with no change to the monitoring mix.
- Kraken V4 uses [AudioBillieT2](https://apps.razer.com/synapse/products/1387/mw/AudioBillieT2.3e1a95935692f9ab24ad.js) on `056B` and [AudioBillieT2Dongle](https://apps.razer.com/synapse/products/1387/mw/AudioBillieT2Dongle.6b46d87b73f4b631de07.js) on `056C`. Both local firmware checks use USB interface 5, 64-byte report 2 and inner query `02 00 00`. Only the first four of the 24 returned bytes describe the selected component. Tests reject forwarded replies, missing first versions, malformed headers, timeouts and incorrect checksums. The separate Kraken V4 Pro decoder still compares processor versions.
- After an explicit scan, 26 mice and 14 keyboards can query the listed Bluetooth battery. The [input tests](../crates/engine/src/catalog/ble/accessory.rs) check each ID against the paired service. These routes use the Rz30 battery list, a raw level from 0 to 255 and a separate charge report on rechargeable models. The [Kraken Kitty V3 BT reader](../crates/engine/src/catalog/ble/rz40.rs) instead checks the edition and reads a percentage for battery zero. Fixtures use the Synapse 4 command definitions for each family. They do not establish that every firmware advertises the service.
- Kraken BT 0309, 0530 and 0534 select [AudioAWKittyBLE](https://apps.razer.com/synapse/products/1328/mw/AudioAWKittyBLE.5eefac33a538b6438f8d.js) and the same [EQ tasks](https://apps.razer.com/synapse/products/1328/mw/3487.f9eadc3d3cc14429169d.js). The [scripted tests](../crates/engine/src/catalog/ble/equalizer/tests.rs) cover the paired 416d656c service, direct product reply, four selector and four band commands, and readback of both sides before and after each individual change. Custom recall and writing ten bands require separate actions. Advertised names and mobile scan prefixes cannot authorize edits. Firmware retention across a power cycle is unverified.
- The service and product must match the current Bluetooth connection. Two known mice, Naga V3 Pro and [Basilisk V4 HyperSpeed](https://github.com/gh123man/OpenSnek/blob/main/docs/research/BASILISK_V4_HYPERSPEED_BT.md), can report Bluetooth company ID 068E with USB source 02. Windows checks the PnP characteristic [directly on the device](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.genericattributeprofile.gattcharacteristic.readvalueasync) before a profile switch or an rzDevice30 setting change. A rescan can reuse the same subscription. A busy characteristic or a dropped notification stops the operation.
- The [Bluetooth notification tests](../crates/engine/src/catalog/ble/protocol30/tests.rs) follow Razer App Engine 4.0.896. Commands have an eight-byte header and up to 20 bytes per continuation. On seven identified mice the first notification can be a [subscription status](https://github.com/gh123man/OpenSnek/blob/c43b8ee128ab73353ac912bf210b7ca5b7bfab57/captures/ble/windows/2026-06-15-224531-profile-synapse-startup-takeover-pass-1/vendor-att.csv). Only that initial status is discarded. The [Basilisk V3 X](https://github.com/gh123man/OpenSnek/blob/c43b8ee128ab73353ac912bf210b7ca5b7bfab57/docs/research/BLE_REVERSE_ENGINEERING.md) and [Naga V2 Pro](https://github.com/gh123man/OpenSnek/blob/c43b8ee128ab73353ac912bf210b7ca5b7bfab57/captures/ble/2026-10-07-naga-v2-pro-buttons/probe-log.txt#L415-L426) can repeat padding from a preceding packet. UnSynapsed requires the complete declared payload and a matching transaction and status. A missing reply never triggers a second write.
- The same 26 mouse connections use the [Bluetooth power controls](../crates/engine/src/catalog/ble/mouse.rs). Synapse’s rzDevice30 mouse modules use 05/84 and 05/04 for sleep in little-endian seconds. Nineteen editors offer a threshold with 05/82 and 05/02. Atheris offers a 3–10% warning, while 18 models offer low power mode from 5–100%. Tests cover the exact addresses, ranges, reversed byte order relative to USB, stale state and readback. These are simulated transactions.
- The [Bluetooth DPI tests](../crates/engine/src/catalog/ble/dpi/tests.rs) cover all 26 profile 1 readers, a stale profile, mismatched readback, missing stages and unrecognized markers. The [Naga V3 Pro task](https://apps.razer.com/synapse/products/231/mw/763.b616abf7ba015beda730.js) and [Bluetooth transport](https://apps.razer.com/synapse/products/231/mw/rzDevice30.32b0e5bab0ce0249f3f1.js) illustrate the 0B/84 and 0B/04 route. Most writes use zero-based IDs and expect one-based readback. The [Basilisk V4 HyperSpeed](https://github.com/gh123man/OpenSnek/blob/main/docs/research/BASILISK_V4_HYPERSPEED_BT.md) preserves the IDs and extra per-stage bytes. UnSynapsed requires all five stages and checks the active slot on multi-profile models. Reading a table does not prove the effective sensor DPI.
- Thirteen keyboard aliases have the Bluetooth hardware-effect flag in their product editor and the aggregate region reader in the task module. The [BlackWidow V3 Pro editor](https://apps.razer.com/synapse/products/602/ui/static/js/main.9765aa3e.js) and [task](https://apps.razer.com/synapse/products/602/mw/6737.18d0a4819d2700c0878d.js) are one example. The [Pro Type](https://mysupport.razer.com/app/answers/detail/a_id/3799) uses white LEDs. The [Pro Type Ultra editor](https://apps.razer.com/synapse/products/631/ui/static/js/main.9e5aa78e.js) lacks that flag. Its Bluetooth alias remains battery-only.
- The wireless [ARGB controller](https://www.razer.com/gaming-pc-accessories/razer-chroma-light-strip-set) uses [separate port addresses](https://apps.razer.com/synapse/products/3884/mw/6259.c6b8737253738671538a.js) for Bluetooth presets. The [simulated lighting tests](../crates/engine/src/catalog/ble/lighting/tests.rs) cover profile 1, keyboard region 0, controller regions 26–28, changed capability lists, checked replies and ownership changes. The offered set is the intersection of product presets and the device reply. Bluetooth streaming, port sizing and USB zone settings stay separate. Physical Bluetooth results remain unverified.
- The [firmware route tests](../crates/engine/src/catalog/firmware.rs) count 288 dashboard models with a manual installed-version read over 346 connection IDs on Windows and Linux. This includes the Kraken Kitty V3 BT Bluetooth ID after an explicit scan. Of those, 281 models can report a four-part physical device version. Two Stream Controllers use three parts. Four Hammerhead models label the main field as a USB receiver. BlackShark V3 for PlayStation (`101E`) reads the receiver field only. A separate receiver field can be read on 60 connections. macOS omits four camera routes. These are reader capabilities. Actual reports and published versions can be missing independently.
- On 30 December 2026, the [Viper V2 Pro listing](https://apps.razer.com/synapse/products/165/mw/manifest.json) in the review showed 1.4.1.0. The [polling rules](../crates/engine/src/catalog/polling.rs) require 2.0.2.0 on mouse `00A6` for 8,000 Hz via a supported master. [Kitsune](https://apps.razer.com/synapse/products/4115/mw/main.81ed5dc91a596f97101f.js) sets its Synapse support flag to false below 3.0.0.0. Its listed release is 3.2.3.0. The separate `firmwareMinimumRequired` field on seven Blade models remains informational. BIOS, embedded controller and GPU-specific VBIOS entries stay outside this comparison.
- Compared [491 multi-row keyboard layouts on 47 models](keyboard-lighting.md) with the Synapse lighting manifests. BlackWidow Elite (0228) and Huntsman V2 (026C) both use six rows of 22 LEDs in the US wire format, even though the Elite drawing spans seven rows. The Blade 16 (029F) capture reports rows first in `0F/80`. Studio accepts either order for a single RGB keyboard backlight matching the selected edition. It still requires custom effect 8 in `0F/81`. Tests simulate both keyboards and check all six volatile `0F/03` rows and restoration.
- Synapse marks 62 models with `supportReactiveLinking`, including [Mamba TE](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_70_0.json), and 40 with `requireReactiveLinking`, including [Mouse Dock V2 Pro](https://apps.razer.com/synapse/products/241/mw/lighting-manifests/DeviceManifest_241_0.json). Only Goliathus Chroma 3XL has both flags. The manifests have no populated `supportReactiveLinkingDeviceList`. The Studio link checks the chosen input and each destination separately. Input requires a direct USB keyboard, keypad or mouse, an unambiguous match and fresh approval in the foreground. [Mamba HyperFlux](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_105_0.json) names 0068 as its wired ID and 0069 as its dongle, so 0069 cannot be a source. Destinations still need a live effect and a recovery path. Simulations use selected edges only and check focus loss, replacement, disabled lighting and independent targets. Physical behavior remains unverified.
- The [Mamba TE](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_70_0.json) (0046) and [Firefly Hard Edition](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_3072_0.json) (0C00) use `rzDevice25Legacy` on USB interface 0. Synapse encodes Static, Breathing, Spectrum Cycling, Wave and Reactive as one `03/0A` command. OpenRazer's [mouse reports](https://github.com/openrazer/openrazer/blob/master/driver/razermouse_driver.c) use transaction FF except 3F for Breathing. Its [Firefly reports](https://github.com/openrazer/openrazer/blob/master/driver/razeraccessory_driver.c) use 3F except FF for Reactive. Simulations check each combination, the unchanged `03/83` backlight 5 and one attempt after explicit review. The previous effect has no verified reader. These presets stay outside Studio, automatic restoration and onboard profiles.
- [Naga Hex V2](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_80_0.json) (0050) and [Naga Chroma](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_83_0.json) (0053) use `rzDevice25LegacyNoBrightness`. Their Synapse preset path also sends `03/0D` with selector 1. [OpenRGB's device table](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerDevices.cpp) specifies standard (0050) and linear (0053) matrices with transaction 3F. Its [controller](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerController/RazerController.cpp) sends standalone `03/0A` reports for Static, Breathing and Spectrum Cycling on both types. These whole-mouse presets require rechecking `03/83` LEDs 4, 1 and 5 (transaction 3F on 0050, FF on 0053). No `03/0D`, device mode, selector, brightness or profile changes are sent. Reactive lacks a matching standalone report. Simulations cover missing, duplicate and stale reads.
- **Chroma HDK** (`0F09`) exposes four rows of 16 LEDs in [Razer’s lighting manifest](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_3849_0.json). The editor folds the strips into two rows of 32. [Razer’s SDK sample](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/Cpp_UnitTests/UnitTest.cpp#L706-L801) addresses the four physical rows separately. Synapse lighting engine `main.501f0f6f.js` reads strip counts with `getDeviceHWInfo([1], 5)`. Confirm nonempty counts up to 16, matching RGB regions, a restorable effect and support for the custom effect before sending volatile rows. A topology change stops playback. UnSynapsed never forces a hardware scan or configures lengths on this route. Tests use simulated reports.
- [DeathAdder Elite](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_92_0.json) (005C) has two one-cell RGB regions, wheel 1 and logo 4. [OpenRGB's device table](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerDevices.cpp) and [reports](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerController/RazerController.cpp) confirm the extended matrix, transaction 3F and volatile storage 0. [OpenRazer](https://github.com/openrazer/openrazer/blob/master/driver/razermouse_driver.c) also exposes effects separately on each LED. The direct USB editor requires both brightness readings, exact `0F/80` geometry, `0F/81` support and canonical `0F/82` readback for both zones. Studio, Ambient and opted-in games can use these slot-zero edits when both lights report lit effects, Static support and nonzero levels on the live and stored selectors. The two-cell map supplies coordinates for host rendering. No `0F/03` command is used. Continuous updates wait at least 250 ms after each completed change. Each single-zone `0F/02` checks both effects and both sets of levels before and after writing. Only a verified dimming rule can update the expected live brightness. The player leaves stored levels unchanged and never resumes the temporary colors from a saved device profile. Simulations cover partial selections, explicit dark cells in animations, game and Studio handoff, lost replies, dimming, changed peers and restoration. Physical firmware compatibility still needs confirmation.
- Checked field ranges and options, input identities, tabs and panel coverage. The layout registry has 11,096 logical inputs across 213 models. The settings registry describes 5,764 fields across 332 models. A logical key can lack a writable switch ID, and a panel may depend on a live reading.
- Checked the 12 wired keyboard routes with `analogKeyboardV3` against their Synapse `rzDevice25` modules. The Huntsman V3 Pro family (02A6, 02A7, 02B0) specifies USB interface 3. Simulated reads verify 102, 82 and 59 editable switches respectively. The diagnostic uses the editor's existing slot and key checks for 15 actuation records (`02/99`) or 13 Rapid Trigger records (`02/9A`) per full request and a separate Continuous Rapid Trigger flag (`02/A0`).
- The connection records distinguish generic fields matched to a hardware control from the remaining profile fields. Matching uses the editor's group and visibility rules. Special editors, dynamic zones and host effects require separate checks. A match does not prove a write or readback. On a dedicated dock connection, the DPI, mapped buttons and polling fields refer to the paired mouse identified by the route. The generic field lists exclude the dedicated V3 and dock routes.
- Parsed 335 factory templates. The compiled importer recognizes 328 model IDs, including two dedicated editors, Hue global brightness drafts and Seiren Emote reference levels. This is a count of parsers. Coverage varies by setting. The entries for 00B3, 00CF, 02A8, 057C, 0D06, 0D09, 0F45 and 1022 have no device profile importer. Check `import` for each connection.
- [Check your migration](guide.md#first-launch) against your own profiles. Defaults alone cannot establish that a user’s custom actions, layers, timing and firmware settings will transfer.
- Kitsune PC mode (`1013`) uses SagePC on interface 2 with report 4. All seven editions describe a single strip of 32 LEDs. Synapse reads the first reported region on selector 1 and changes brightness with region 0. UnSynapsed requires one matching RGB strip and verifies its level after the change. Other controllers and any unexpected region list are excluded.
- [Kitsune lighting definition](https://apps.razer.com/synapse/products/4115/mw/lighting-manifests/DeviceManifest_4115_0.json), editions 0 and 128–133, and the `rzDevice25SagePC` frame sender agree on one clockwise row. Studio uses two inclusive `0F/03` ranges, 0–24 and 25–31, on live selector 0. The controller middleware distinguishes Spectrum rates 0, 1 and 2 from extended static color tables. The player requires both effects 3 and 8 in the live list, a restorable Spectrum reading, a lit strip and, on Windows, confirmed app control. It checks the selector after entering and leaving Custom Frame. Only the selector can be read back. The row transfer, Chroma Link projection and stop path have simulated coverage. Physical playback remains unverified.

### Import review

The 335 factory records include 324 catalog routes, two dedicated routes and nine outside the import gate. The Windows settings-only probe returned 323 nonempty catalog drafts. The Wireless Control Pod (`0566`) has a separate assignment editor. The PWM fan controller (`0F3C`) can retain port names without a complete fan plan. See [cooling imports](#cooling-imports). The dedicated Naga and dock parsers have separate validation.

Of the other nine templates, three contain only identifiers and names (`057C`, `0F45`, `1022`). Five also contain an empty mapping list (`00B3`, `00CF`, `0542`, `0D06`, `0D09`). The remaining template (`056A`) contains microphone tap assignments. A mute control alone cannot store a tap assignment. The separate product `02A8` has no template.

The [Seiren Emote middleware](https://apps.razer.com/synapse/products/3867/mw/main.05004e37c3639fbf8132.js) configures virtual audio with [Mapping Engine volume and mute controls](https://apps.razer.com/synapse/products/3867/mw/6120.b79b143163af99629bd5.js). The importer keeps valid microphone and playback percentages with their own switches for comparison. The [display and USB audio adapter](usb-audio.md#seiren-emote) have separate IDs. The profile does not identify a unique endpoint or establish an equivalent physical gain. Tests verify that these references supply no hardware settings on either ID.

The [Hue lighting handler](https://apps.razer.com/synapse/products/769/mw/9420.023f61962346b0fb6fd5.js) uses the profile’s enabled flag and percentage for global brightness, or a separate region list for individual lights. The [local importer](../crates/import/src/synapse/profiles/settings/hue.rs) requires an explicit global flag and keeps only the level and switch. The factory record and synthetic non-default records exercise the parser. A backup round trip and simulated clicks check that copying a level to a stopped stream leaves other choices untouched. These checks do not establish compatibility with every installed Hue database or bridge.

The [field review](../crates/import/src/synapse/profiles/fields.rs) uses the selected profile after applying shared settings and assignment choices. Catalog comparisons set aside one field at a time in a private copy and compare the connection values, editor preferences, DPI axes and rejected value count. Identical defaults and redundant aliases may have no visible effect. Dedicated profile validation can reject a whole record. Assignment counts come from the conversion step. The review never resolves an extra macro or exports setting values. The limits on comparisons and displayed names are independent of the import size limits.

### Imported polling and idle timers

Synapse's [00CC editor](https://apps.razer.com/synapse/products/204/ui/static/js/main.49fe9255.js) and [00CC game event handler](https://apps.razer.com/synapse/products/204/mw/7846.1f9981f0f85929024d1b.js) distinguish the numeric in-game switch from its two rates. All 15 reviewed editors compare the switch to 1. Three templates start with a boolean false. [Import tests](../crates/import/src/synapse/profiles/settings/power.rs) vary the switch while holding rates constant on 11 dual-connection and three wireless-only catalog models, and exercise the separate Naga V3 Pro importer. The catalog remembers the source switch as descriptive information only.

The [0258 keyboard handler](https://apps.razer.com/synapse/products/600/mw/6737.69c78d4676c42549503d.js) converts minutes to seconds before requesting a timeout. Keep the enabled flag independent. Use the older `powerSavingValue` only when the nested timeout is absent. Changing `sleepModeInSeconds` or `ledPowerSettings` alone leaves timers unchanged. The reviewed templates contain these names but the corresponding setters did not establish a current use for them.

### Cooling imports

The [PWM PC Fan Controller](https://apps.razer.com/synapse/products/3900/mw/main.3aaef3c1c1389d8a0d21.js) template copies a thermal program into each named port. The [Laptop Cooling Pad](https://apps.razer.com/synapse/products/3907/mw/main.71e39020909792529aa9.js) template references its speed table and shared curves. A literal-only extraction omits those references, so a sparse test fixture cannot establish what an installed profile actually contains. Import tests cover both complete and partial records. A missing speed remains unset, PWM labels survive without a fan plan, and fan requests still require a current device read.

### Imported Turbo assignments

All 77 mouse and eight gamepad models use the seven-per-second fallback for a keyboard assignment with an enabled `keyboardGroup.turboMode.isTurbo` boolean and no `keysPerSecond`. Examples of the Synapse converters include [008F](https://apps.razer.com/synapse/products/143/mw/7846.f61ac09d901526264e32.js), [00A7](https://apps.razer.com/synapse/products/167/mw/763.5faeb72e96d4b11b6951.js) and [00E7](https://apps.razer.com/synapse/products/231/mw/763.b616abf7ba015beda730.js). This is a comparison of local conversion rules. Each input still requires support for that action. The importer reports the inferred speed, rejects malformed explicit rates and does not infer a keyboard rate for other families, mixed schemas or combined software actions. Tests compare encoded assignments for both mouse import paths without sending input.

### Packaged games

The [Windows scanner](../crates/engine/src/games/installed/package/native.rs) requests main packages for the [current user](https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager.findpackagesforuser) only. It reads [app list entries](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.package.getapplistentries) on Windows 10 version 2004 and later. It never opens a launch URI or interprets arguments.

The [resolver](../crates/engine/src/games/installed/package/discovery.rs) checks the registered family, publisher, version and application ID against the local [application declaration](https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-application) and the [GDK executable list](https://learn.microsoft.com/en-us/gaming/gdk/docs/reference/system/microsoftgameconfig/elements/microsoftgameconfig-element-executablelist) when present. A direct result requires a regular executable inside the versioned package folder. Shared targets, conflicting declarations and mutable installation paths require manual review. Protected folders, hidden app entries, missing files, outdated registrations and unsupported package layouts can leave titles out of the results. Tests use synthetic registrations, directories and manifests.

### Direct USB audio rows

The [Mako X lighting manifest](https://apps.razer.com/synapse/products/1453/mw/lighting-manifests/DeviceManifest_1453_0.json) and the model’s `rzDeviceJolie` lighting sender both describe one row of ten LEDs on interface 0. The first wire address is the lower left light at visual row 5, column 2. The last is at row 4, column 1. The row uses report 7, audio target 3, an incrementing transaction counter and `0F/03` with 35 data bytes. The player first checks `07/9A` for a PC link and normal external power. The middleware marks PD codes 1 and 2 as normal. Low power blocks frames and still permits guarded release.

The [Kraken V4 X Sensa](https://apps.razer.com/synapse/products/1439/mw/lighting-manifests/DeviceManifest_1439_0.json) and Hammerhead V3 Chroma use one pixel each on report 2. The model-specific protocol 4.0 senders for 1439, 1453 and 1465 put the actual write length at bytes 4 and 6, including the report ID in the offsets. The older shared sender left 80 at byte 6. The player uses the model-specific encoding and never retries a write with another format. Kraken Kitty V3 uses a separate transport.

All four routes require a single matching RGB region, effects 3 and 8, a live level above zero, normal mode and the default Spectrum selector on profile zero. Mode and effect have readback. Rows have no reply. Tests simulate exact lengths, layouts, ownership changes, incomplete starts and restoration. Physical playback remains unverified. The [Mako](https://apps.razer.com/synapse/products/1451/mw/lighting-manifests/DeviceManifest_1451_0.json) has twelve addresses and a ten-pixel sender, so streaming stays unavailable on `05AB`.

### Display and idle lighting

The 41 primary models with local **Switch Off Lighting** cards have a display switch. Of the 27 with an idle field, 15 also set `hideLightingIdle` in the device configuration. This flag describes a control in Synapse. It cannot establish a firmware timer or a safe way to restore a light. The [display and idle rules](guide.md#display-and-idle-lighting) use desktop activity and remain opt-in.

- Monitor Stand Chroma (`0F59`) keeps its existing **Customize** key. Each live zone requires a fresh layout and level read. A changed zone or a change in ownership prevents restoration on that zone.
- Kraken Ultimate (`0527`) and Kraken Kitty V2 (`0560`) can switch a lit Static or Breathing preset off using only the [volatile mode register](../crates/engine/src/catalog/kraken/game/transfer.rs) at `172D`. The rule compares two snapshots of the mode and four bytes at `1741` before and after each change. Only one request can be in flight. Neither RGB nor intensity is written.
- Kraken V3 Pro on USB (`052D`) or the receiver (`052C`) uses the two-color custom frame in [AudioNXPDevice](https://apps.razer.com/synapse/products/1325/mw/AudioNXPDevice.251982d47b333d499bbf.js). A single black pair targets the attached headset, selector 2, extension `8C`. The rule requires a unique route, stable child identity and level, and lossless `8D` readback. A second connection, existing custom frame or unsupported meter interval blocks the rule. Tests cover lost replies and changes to the selected headset, brightness or effect. Neither headset route grants a sleep or reconnect rule.
- The USB players for `055A`, `055C`, `0568`, `059F`, `05AD`, `05B6`, `05B9` and `1013` can darken their own frames. Only the current player on that USB arrival receives the rule. On wake the player rechecks its usual ownership conditions. Idle is available only where defined. There is no brightness edit, independent sleep rule or automatic restart after replacement.
- The reviewed single pictures below lack reversible effect readback. A stored brightness selector, ambiguous child device or unverified Bluetooth route also leaves the card unavailable. Existing profiles retain these local choices. Simulations cover unavailable switches, changed controllers, missing desktop state, display precedence and interrupted playback. Physical wake behavior remains unverified.

### Reviewed Studio pictures

The lighting page offers a [single picture](guide.md#send-one-picture-from-studio) on ten USB models. This is separate from Studio playback. The SDK 2.5 LED Lighting commands have a matrix effect setter (`03/0A`), row (`03/0B`) and bar (`03/0C`) but no paired effect reader. The old Chroma effect reader (`0F/82`), basic LED reader (`03/82`) and extended matrix command (`03/8D`) each describe a different command family. A picture needs a fresh confirmation every time.

- The [BlackWidow Chroma manifest](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_515_0.json) and the TE, Overwatch, X and V2 variants name `rzDevice25LedMatrix`. Its lighting engine stages six RGB rows in ascending order, each `FF row 00 15` followed by 22 colors. The mode selector is `03/0A 05 00` after the rows. [OpenRazer keyboard reports](https://github.com/openrazer/openrazer/blob/master/driver/razerkbd_driver.c) give transaction FF for `0203`, `0209`, `0211` and `0216`, and 3F for `0221`. The player requires the reported `00/86` regional layout and edition before staging and again before activation.
- The two `rzDevice25Legacy` products use one bar, transaction FF. On `0046` the wheel is at 15 and the logo at 14. On `0C00` the right edge starts at zero. Both Nagas use the three-cell `rzDevice25LegacyNoBrightness` bar with transaction 3F. Its Custom Frame branch skips `03/0D`. The wire order is wheel, logo, thumb. The alternative drivers use different frame types on the Nagas. UnSynapsed attempts only the lighting manifest’s route and stops on any failed acknowledgement. Physical firmware support remains unverified.
- For `0239`, one shared visual color uses the existing whole-backlight Static command with no row transfers.
- [The still table](../devices/led-stills.tsv) covers 101 edition and layout combinations across 56 diagrams. Gaps are black. The checker compares the exact wire order and dimensions for each edition. `0211` layout 1 has conflicting edition records, `0216` layout 12 addresses column 22 beyond the row, `0221` layout 9 has hidden cells and layout 12 shares one address between keys. All four are excluded.
- A unit change, receiver, opt-out or missing, dark or changed brightness rejects the picture. A lost row, a lost activation response or a lighting handoff stops the operation. A partial picture can remain. Tests cover simulated reports and manual recovery instructions. No color readback or automatic retry is assumed.

### Synapse 3 records

The [profile archive reader](https://apps.razer.com/synapse/profiles/static/js/6360.49064bb7.chunk.js) identifies the source device by decimal product ID. It groups XML profiles with the feature directory named for each profile ID. The [migration tool](https://apps.razer.com/profile-migration/static/js/main.8393ff51.js) also identifies macros, lighting packs and game entries. Its mapping records distinguish the physical input, layer, output group, keymap and analog action level.

The [local importer](../crates/import/src/synapse/profiles/migration.rs) reads one chosen directory or archive. It converts recognized XML fields into drafts for the existing per-model readers. The [synthetic tests](../crates/import/src/synapse/profiles/migration/tests.rs) cover account boundaries, malformed and duplicate IDs, skipped actions, macro dependencies, transport-specific rates, keypad slots, lighting projects and both kinds of game associations. Repeat imports compare the rewritten drafts with the saved copies.

Only an executable filename can reach link review. Unknown record layouts, ambiguous IDs, missing destinations and unsupported device editors stay unresolved. In particular, a dedicated mouse profile requires additional data that these XML fixtures do not establish. The tests use no customer data or physical devices. They do not establish that every version of the Windows account store uses the same directory names.

### Imported profile switches

The [Naga V3 Pro task module](https://apps.razer.com/synapse/products/231/mw/763.b616abf7ba015beda730.js) routes a specific profile by GUID with optional `lightpacId`. Its inter-device action carries the target `interPID` and a nested navigation group. UnSynapsed keeps these fields as inert suggestions only. The importer stages the final local names first, then matches the original ID within one account and model. Serial numbers, container IDs, paths and application grants play no part. A separate numeric slot keeps its existing validation.

The synthetic package tests cover the dedicated 00E7 and catalog 00A7 paths, matching and missing destinations, name collisions, both plate and body controls and local export privacy. Installed-store tests also cover 0257 inter-device actions, two account roots with the same GUIDs and excluded targets. The frequency of these records in real libraries is unknown.

### Studio import and offline layouts

The Synapse 3 `.ChromaEffects` importer reads visual rows and columns from XML. Synapse Studio’s migration code (`main.0b34ec4f.js`, modules 8480, 2904 and 6257) establishes layer order, group visibility, timing units, the two left Shift positions and the Firefly V2 Pro column offset. The [lighting import guide](guide.md#import-studio-lighting) covers approximations and review.

Module 8480 takes the Wheel direction and global canvas center from the first region of the layer. It multiplies Synapse 3 grid positions and center coordinates by 40 and preserves the angle in degrees. Studio 4 swaps exposed device dimensions on quarter turns. The canvas editor (`EditorCanvas.3e7d9a22.js`) rotates clockwise and stores both precise canvas coordinates and a grid approximation. The importer uses one scale for the device rectangles and off-device centers. Missing sizes use the local drawing scale. Extra drawings retain local ordinals without source identifiers and share the model output. A missing position or invalid center gets a review note. Module 2904 has no Synapse 3 Tidal conversion. The Synapse 4 JSON importer still accepts Tidal’s own color pair and speed.

The Studio converter maps `onkeypress` and `onselectedkeypress` to different start modes. The lighting engine (`main.501f0f6f.js`) sets separate mode bits for those starts and for a toggle end. It passes the cycle count separately. The random mode has no distinct input bit. UnSynapsed uses a per-playback phase offset and reports that approximation. Release starts and stops are local controls. Tests exercise both edges with simulated input, including a disconnected non-keyboard destination. No imported file authorizes a live keyboard connection.

The `preview` rows in `devices/leds.tsv` use visual IDs, normalized light bounds, key mappings and groups. Their device dimensions are zero and `-` means no physical LED address. The editor, file validation and the still picture sampler can use those drawings. Streaming lookups and frame matching exclude them. The XML and JSON readers apply the same [edition checks](../crates/engine/src/studio/exchange/chroma/editions.rs). An omitted JSON layout can use a unique drawing. A declared layout must match.

The drawings use numeric visual cells from the Razer lighting manifests. For example, the [Naga Hex V2](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_80_0.json) and [Naga Chroma](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_83_0.json) have the same three positions and different thumb regions. Studio keeps those separate. The BlackWidow variants share drawings only when every visual key, scan code and region agrees. [Overwatch](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_529_0.json) layout 1 declares layout 7 and is excluded. On the [Blade 16](https://apps.razer.com/synapse/products/736/mw/lighting-manifests/DeviceManifest_736_0.json), layout 12 declares another product (`029E`). The Blade 18 layout with that number belongs to its own model.

One visual cell can represent a whole light. The [Blade Stealth 13 Base](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_569_0.json) shares one backlight across many keys. The Mako has one visual position for twelve physical addresses. The Kraken V4 and Kitty V3 Pro receivers (`056C`, `0588`) repeat the USB visual maps. Kitty V3 Pro BLE (`0589`) has no equivalent map in the capture. A region outside the visual grid does not assign colors to unrelated lights.

For `0221`, 16 base layouts have matching LED and key data in the manifest. Edition 128 shares layouts 1, 3, 4, 6 and 7. Edition 129 also shares 11 and 12. The Firefly’s edition 1 has the same visual layout as the base mat. Only the base DeathAdder Elite visual map is accepted on import. Its edition 128 assigns the logo differently. Changing these records requires checking the exact model, edition, layout, visible cells and key assignments against the lighting manifest.

### Mouse calibration

The Smart PixArt surface editor covers 11 models on 15 USB or receiver paths. The model-specific lists include 256 mat choices with ten lift-off levels each. Ten models also accept separate landing levels. Nine offer new custom samples. Model `0083` uses symmetric presets only, and `0094` offers preset mats without a custom entry. The Cobra and Basilisk V3 X HyperSpeed use a simpler sensor that stores a single level for the selected mat.

Profile and simulated report checks cover both tracking modes, the sensor tables, interrupted sampling and partial changes to paired thresholds. An actual sensor must return a recognized mode and restorable parameters before a write. These checks do not verify the physical lift distance or the availability of every read command on every firmware revision.

### Compare local manifests

Use `UnSynapsed --check-catalog path/to/AvailableDevices.json` to check the dashboard IDs alone. To review device metadata offline, keep each capture in its original directory structure under a separate root.

- `dashboard/AvailableDevices.json` lists the products and connections.
- `products/{model}/mw/manifest.json` lists editions, firmware guidance and resource checksums.
  See the [firmware article review](firmware-listings.md) for eleven listings with unresolved model matches, separate model-number guides and general support pages.
- `products/{model}/mw/lighting-manifests/DeviceManifest_{pid}_{edition}.json` takes precedence over the copy under `lighting-engine/manifest/`. All three numbers in these paths are decimal.

From the repo root, run the following with Python 3.10 or newer. Omit `--baseline previous` for a single capture.

```sh
python -IB tools/check_manifests.py current --baseline previous
```

The report prints model and connection IDs in hex, followed by the decimal edition for lighting records. Review `?` findings such as shared firmware guides, conflicting product IDs and frame dimensions. A file can describe unused rows or share a layout with another edition. `+`, `-` and `~` mark added, missing and changed records in the supplied files. Compare captures of equal scope before treating a missing file as a removal.

The lighting checks compare visual positions and device addresses against each frame map, including direction and bounds. Offline drawings are checked against visual positions, regions and key assignments without inferring wire order. A repeated record is harmless. Two distinct visual cells on one address need a verified grouping before they can share a physical LED. See the [Ornata layout checks](keyboard-lighting.md). A different embedded product ID is a separate finding. For example, the Barracuda X Chroma files for editions [0](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_1396_0.json), [128](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_1396_128.json), [129](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_1396_129.json) and [131](https://apps.razer.com/synapse/products/1396/mw/lighting-manifests/DeviceManifest_1396_131.json) identify `0574` outside and `0573` inside. Six distinct positions without independent regions do not establish six adjustable headset zones.

The tool reads local JSON and the repo's catalog and lighting tables. It never follows links, runs packages or enables controls. Use `python -IB -m unittest discover -s tools` to test it.

## Discrepancies and limits

- Synapse middleware for products 3858 and 3880 identifies the Raptor 27 inputs in HDMI, DisplayPort and USB-C order. The dashboard omits RZR1400 and RZR1401 on the original model. All six EDID codes are identification only. The [display driver](../crates/engine/src/catalog/display.rs) routes a matching panel to 0F12 or 0F28. Only those main entries can address a USB lighting stand.
- The generic stage editor supports adding and removing stages on 66 mouse models across 96 connections, in addition to the dedicated mouse editor. Writes require a valid live table. The DeathAdder V3 Pro entries 00B6/00B7 and 00C2/00C3 use 30,000 DPI.
- The captured UI and device middleware disagree on maximum DPI for 00C4 (26,000 vs 20,000), minimum DPI for 009C (200 vs 100) and independent axes for 005C, 0065, 0073 and 0096. The editor follows the captured UI. These require hardware confirmation. Stage validation checks the model's range, increment and axis rules.
- 17 layouts included extra default keys or mouse labels without a corresponding physical input. These are excluded from the input map. 0069 remains a distinct model. The product configuration identifies 00B5 as Bluetooth and 00B4 as the receiver. The additional IDs 0A62, 0A6D, 0F6E and 1020 are Bluetooth aliases. Shared or generic IDs 00FD and 0A65 have no automatic write target. The two Turret receivers require a separate reply from each peripheral.
- Three factory defaults conflict with the captured editor and are skipped. Atheris (0062) supplies 30% for a 3–10% battery setting. BlackWidow Essential (0237) and Core X V2 (0F51) supply Spectrum where the captured editor offers static and breathing. Other supported fields can still import.
- The [Mamba Tournament Edition (0046)](https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS/MS-7693/46D7F1FE2CE4/UBUNTU-20.04/5.4.0-31-GENERIC/X86_64/7F19BEE683) and [DeathAdder Elite (005C)](https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS/MS-7821/4AC7776BF4B8/GENTOO/5.9.0-RC3/X86_64/E86BF6DFB8) USB descriptors show a 16-byte interrupt endpoint on interface 1. Their Synapse modules use private report 4 with codes 32 and 33 for the DPI buttons. On Windows, the [HID input buffer](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidpi/ns-hidpi-_hidp_caps) can be larger than an individual report. Tests cover both the declared array and a 16-byte buffer with zero padding. These endpoint sizes alone do not establish the actual array width on either mouse.
- The Naga V2 Pro mapping path uses the requested layer as in the model 167 Synapse module (`02/8C`, ten bytes). Two wired captures each returned mode zero on all 180 reads across the live bank and two saved slots, including buttons with distinct Standard and HyperShift actions. The tests exercise these patterns with synthetic assignments. Verification on the included receiver and compatible docks is simulated.
- Hardware checks were limited to the two Nagas and Mouse Dock V2 Pro. V2 standard tracking was read on a wired mouse. Asymmetric configuration replies and both V2 calibration write modes still require physical verification. The broader audit is a comparison of data and code, with simulated protocol tests. Physical pairing, Wi-Fi provisioning, other devices and the new hardware writes need independent device testing. Saving a listed local assignment opts that control into playback. Bluetooth control requires a supported, connected device. The app uses WinRT on Windows, BlueZ on Linux and Core Bluetooth on macOS. Firmware checks are manual. UnSynapsed does not use a Razer account or flash firmware.

## Selected hardware paths

These groups cover the 81 devices that needed additional protocols in the Windows audit. Verification used device documentation, model-specific middleware and simulated replies. None of these 81 was physically tested. See `--audit-catalog` for the current per-connection list.

| Models | Implemented controls and limits |
| --- | --- |
| 39 audio, 5 earbuds, 3 speakers, 1 audio earphone | Selected USB or receiver routes provide playback EQ, brightness, power saving, sidetone, indicators or Do Not Disturb. Six Kitty models use Bluetooth for brightness and sleep settings. Three also expose separate playback and microphone EQs. Kraken Kitty V3 BT reports battery and firmware through a separate Bluetooth protocol. Three audio adapters use hardware-backed Windows microphone controls. [Linux app audio](controls.md#linux-audio-for-other-apps) processes supported software effects separately from device controls. |
| 4 microphones, 1 mixer, 1 capture card | Microphone endpoint volume or mute where available, a dedicated Seiren V3 Mini mute command, compatible gain and indicator controls, mixer routing and processing, and four independent [Ripsaw HD monitoring levels and mutes](https://apps.razer.com/synapse/products/3331/mw/rzDeviceKateT2.3469b74f9a04a259da6e.js). Local mixing requires a running audio session. |
| 8 gamepads, 1 arcade controller | PC polling, D-pad directions, circular stick mode, sleep and instant switching vary by controller. The eight gamepads use the slots reported by firmware on 15 PC connections (up to four slots per controller). Console connections and the arcade controller are excluded from this slot handling. |
| 7 cameras | Windows and Linux driver controls and selected vendor features. Availability depends on reported ranges, manual or automatic mode and the selected camera. |
| 3 accessories, 2 chairs, 1 eGPU | Haptics, inactivity settings or lighting by model. The Head Cushion and Wireless Control Pod use Bluetooth. The Pod offers a battery read, explicit mode changes and six local gestures. |
| 2 Stream Controllers | USB serial firmware queries and screen brightness commands on Windows, Linux and macOS. An acknowledgment confirms receipt only. A separate [optional Windows connection](controls.md#stream-controller-profiles) reads and confirms profile changes through Loupedeck. |
| 1 mainboard | B550 Taichi Razer Edition via its ASRock USB controller on Windows and Linux. Verify presence and configured counts on ARGB 1 and 2. The local editor and profile importer follow rows 2 and 3 in editions 0, 128 and 129. Ignore the third header in edition 129. Only independent static headers permit a temporary color change. No firmware commit. |
| 1 Hue integration | Pair a local v2 bridge, switch or dim individual lights, or stream an effect to an existing [Entertainment area](guide.md#philips-hue). |
| 1 unknown product | 02A8 has a dashboard ID only. No hardware command can be selected from this entry. |

Protocol references include [Loupedeck commands](https://github.com/foxxyz/loupedeck/blob/master/constants.js), the [Polychrome USB implementation](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/ASRockPolychromeUSBController/ASRockPolychromeUSBController.cpp), [Bluetooth GATT](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/gatt-client), [Control Pod modes](https://mysupport.razer.com/app/answers/detail/a_id/13579), [Hue bridge certificates](https://github.com/openhue/openhue-go/blob/main/certs.go) and [Hue light resources](https://www.openhue.io/api/openhue-api/light).
