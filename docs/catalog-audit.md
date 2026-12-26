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

The December 2026 dashboard contains 336 models. On Windows, **333 models have a setting write or pairing path**. Two more use separate commands. The Wireless Control Pod can enter pairing or Audio mode, and the PWM PC Fan Controller can start or restore a fan program. Product 02A8 has identification metadata only.

On Linux, the compiled inventory includes 328 models with a setting write or pairing path and two with separate commands. Six have no hardware route on this platform. In addition to 02A8, these are USB Sound Card (0529), Seiren V2 Pro (0542), Seiren V2 X (0543), Hammerhead V3 (058C) and Seiren Emote (0F1B). These counts describe the software. Physical testing depends on the device, connection and host.

Run `UnSynapsed --audit-catalog` for an offline JSON inventory. This command opens neither hardware nor personal profiles. Check `platform` and the exact connection under `models`. Of 487 unambiguous Windows connections, 403 expose a write or pairing command, 10 expose readings without a standard setting write and 74 lack a hardware path. A model can appear on several connections.

`writable` counts setting writes and pairing. `read_only` lists individual readings and may coexist with writes. `separate_actions` lists other operations, including mode changes and fan sessions. `acknowledgment_only` flags writes without a value readback. The broader count in `models_with_commands_including_sessions` includes the two models with separate commands. `shared_ids` lists ambiguous identifiers. Check live availability before editing.

`chroma_game_candidate` means the connection has a [game lighting](guide.md#game-lighting) route. The device must still expose usable lighting zones. On Linux, `pipewire_app_audio` lists the [temporary playback and microphone routes](controls.md#linux-audio-for-other-apps) offered on that connection. The inventory never starts a session.

For [Snap Tap](guide.md#snap-tap), check `snap_tap` on the exact connection. `firmware` means the app can read and edit a device table if the installed firmware supports it. `software` means reviewed pairs work while a linked game has focus. Linux requires a local X11 session for software pairs. The top-level `legacy_software_snap_tap` list covers older connection IDs from `--catalog` outside the dashboard counts. An explicit `null` means that connection has no compiled Snap Tap backend. Older releases may omit both fields; this does not establish support or lack of support. These fields describe compiled capabilities, not live device readings or successful hardware tests.

## Onboard profiles

The [memory registry](../devices/onboard.tsv) covers every model. The [guide](guide.md#storing-profiles-on-the-device) explains how to review, save and switch profiles. The following counts describe implemented routes. Physical testing of standalone switching was limited to the Naga V3 Pro through the Mouse Dock V2 Pro.

| Device family | One slot | Multiple slots |
| --- | ---: | ---: |
| Mouse | 34 | 33 |
| Keyboard | 1 | 39 |
| Keypad | 0 | 1 |
| Gamepad | 0 | 8 |
| **Total** | **35** | **81** |

For controllers with `onboard.reported_slots_only`, the slot count is an upper bound. Saving and activation require an ID from the connected controller.

Of the 81 multi-slot models, 56 expose programmable navigation and 79 advertise a physical switching mechanism. These groups overlap. In `onboard.navigation`, U/D means cycle up/down, N/P means next/previous and S means a specific slot. A dash means no verified programmable navigation. `profile_route` identifies how a connection accesses storage. Bluetooth supports reading slots on 12 connections and choosing an existing slot on four. A supported dock can address its paired mouse. The catalog identifies 76 models with onboard macro storage, subject to action, size and connection limits.

The remaining 220 models have no enabled general profile route. The [Reclusa X Mini 65%](https://dl.razer.com/master-guides/RazerSynapse4/RECLUSAXMINI65-00000739-en.pdf#page=13) (`02E3`) uses fixed device settings and local profiles. Its device page explicitly disables onboard profile storage. The dashboard lists `02A8` without enough information to select a hardware protocol. Equalizer presets alone do not qualify as device profiles.

### Reconnecting a device

The Windows inventory lists [settings that can resume](guide.md#what-happens-on-reconnect) through the shared catalog editor on 352 connections across 299 models. The dedicated mouse and dock editors handle their own settings. A listed control still needs a verified edit on this computer and a compatible device reading.

| Inventory field | What it means |
| --- | --- |
| `profile_restore` | Settings the app checks when a profile becomes active or the device reconnects. |
| `device_restore` | Settings shared across profiles on this computer. The app checks them only on reconnect. |
| `firmware_profiles` | The controller supplies the active slot on reconnect. |
| `firmware_settings` | Settings the app reads from the device on arrival. `device_sleep_timer` identifies models with a firmware-managed sleep timer. |
| `headset_restore` | The audio subset for older catalog readers, covering 47 connections across 37 headset and earbud models. |
| `headset_presence` | The receiver can report a wireless reconnect. This is available on 32 connections. |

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
| Microphone | 7 | 7 | 0 | 0 |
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
| **Total** | **336** | **333** | **2** | **1** |

## What was checked

- Checked the USB routing keys in all 335 available middleware modules. They combine vendor, product and device container. The desktop app groups physical interfaces using Windows containers, Linux USB parents or macOS USB registry entries. Tests cover repeated interface records, two devices with a common ID, disconnects and stale requests. These checks do not establish physical compatibility for every model.
- Compared all 485 dashboard connection IDs to the catalog. Cross-checked the 335 available device pages and middleware manifests against local input layouts, panel fields, controls and art. Product 02A8 lacks source metadata, a usable page, a protocol and artwork. It stays identification-only.
- Checked field ranges and options, input identities, tabs and panel coverage. The layout registry has 11,096 logical inputs across 213 models. The settings registry describes 5,757 fields across 332 models. A logical key can lack a writable switch ID, and a panel may depend on a live reading.
- The connection records distinguish generic fields matched to a hardware control from the remaining profile fields. Matching uses the editor's group and visibility rules. Special editors, dynamic zones and host effects require separate checks. A match does not prove a write or readback. On a dedicated dock connection, the DPI, mapped buttons and polling fields refer to the paired mouse identified by the route. The generic field lists exclude the dedicated V3 and dock routes.
- Parsed 335 factory templates. The compiled importer recognizes 324 models, including two with dedicated editors. Coverage varies by setting. The connections for 00B3, 00CF, 02A8, 0301, 0542, 056A, 057C, 0D06, 0D09, 0F1B, 0F45 and 1022 have no device profile importer. Check `import` for each connection.
- [Check your migration](guide.md#first-launch) against your own profiles. Defaults alone cannot establish that a user’s custom actions, layers, timing and firmware settings will transfer.

## Discrepancies and limits

- The generic stage editor supports adding and removing stages on 66 mouse models across 96 connections, in addition to the dedicated mouse editor. Writes require a valid live table. The DeathAdder V3 Pro entries 00B6/00B7 and 00C2/00C3 use 30,000 DPI.
- The captured UI and device middleware disagree on maximum DPI for 00C4 (26,000 vs 20,000), minimum DPI for 009C (200 vs 100) and independent axes for 005C, 0065, 0073 and 0096. The editor follows the captured UI. These require hardware confirmation. Stage validation checks the model's range, increment and axis rules.
- 17 layouts included extra default keys or mouse labels without a corresponding physical input. These are excluded from the input map. 0069 remains a distinct model. The product configuration identifies 00B5 as Bluetooth and 00B4 as the receiver. The additional IDs 0A62, 0A6D, 0F6E and 1020 are Bluetooth aliases. Shared IDs 0904, 0A21 and 0A65 have no automatic write target.
- Three factory defaults conflict with the captured editor and are skipped. Atheris (0062) supplies 30% for a 3–10% battery setting. BlackWidow Essential (0237) and Core X V2 (0F51) supply Spectrum where the captured editor offers static and breathing. Other supported fields can still import.
- Hardware checks were limited to the two Nagas and Mouse Dock V2 Pro. V2 standard tracking was read on a wired mouse. Asymmetric configuration replies and both V2 calibration write modes still require physical verification. The broader audit is a comparison of data and code, with simulated protocol tests. Physical pairing, Wi-Fi provisioning, other devices and the new hardware writes need independent device testing. Saving a listed local assignment opts that control into playback. Bluetooth control requires a supported, connected device. The app uses WinRT on Windows, BlueZ on Linux and Core Bluetooth on macOS. Firmware checks are manual. UnSynapsed does not use a Razer account or flash firmware.

## Selected hardware paths

These groups cover the 81 devices that needed additional protocols in the Windows audit. Verification used device documentation, model-specific middleware and simulated replies. None of these 81 was physically tested. See `--audit-catalog` for the current per-connection list.

| Models | Implemented controls and limits |
| --- | --- |
| 39 audio, 5 earbuds, 3 speakers, 1 audio earphone | Selected USB or receiver routes provide playback EQ, brightness, power saving, sidetone, indicators or Do Not Disturb. Six Kitty models use Bluetooth. Three audio adapters use hardware-backed Windows microphone controls. [Linux app audio](controls.md#linux-audio-for-other-apps) processes supported software effects separately from device controls. |
| 4 microphones, 1 mixer, 1 capture card | Microphone endpoint volume or mute where available, a dedicated Seiren V3 Mini mute command, compatible gain and indicator controls, mixer routing and processing, and four Ripsaw HD monitoring levels. Local mixing requires a running audio session. |
| 8 gamepads, 1 arcade controller | PC polling, D-pad directions, circular stick mode, sleep and instant switching vary by controller. The eight gamepads use the slots reported by firmware on 15 PC connections (up to four slots per controller). Console connections and the arcade controller are excluded from this slot handling. |
| 7 cameras | Windows and Linux driver controls and selected vendor features. Availability depends on reported ranges, manual or automatic mode and the selected camera. |
| 3 accessories, 2 chairs, 1 eGPU | Haptics, inactivity settings or lighting by model. The Head Cushion and Wireless Control Pod use Bluetooth. The Pod offers a battery read, explicit mode changes and six local gestures. |
| 2 Stream Controllers | USB serial firmware queries and screen brightness commands on Windows, Linux and macOS. An acknowledgment confirms receipt only. Profile changes through the Loupedeck app are outside this protocol. |
| 1 mainboard | B550 Taichi Razer Edition via its ASRock USB controller on Windows and Linux. Check LED counts and change a single independent ARGB header already in static mode. No firmware commit. |
| 1 Hue integration | Pair a local v2 bridge, switch or dim individual lights, or stream an effect to an existing [Entertainment area](guide.md#philips-hue). |
| 1 unknown product | 02A8 has a dashboard ID only. No hardware command can be selected from this entry. |

Protocol references include [Loupedeck commands](https://github.com/foxxyz/loupedeck/blob/master/constants.js), the [Polychrome USB implementation](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/ASRockPolychromeUSBController/ASRockPolychromeUSBController.cpp), [Bluetooth GATT](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/gatt-client), [Control Pod modes](https://mysupport.razer.com/app/answers/detail/a_id/13579), [Hue bridge certificates](https://github.com/openhue/openhue-go/blob/main/certs.go) and [Hue light resources](https://www.openhue.io/api/openhue-api/light).
