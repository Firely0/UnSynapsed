# Blade 16 HyperBoost

On Windows and Linux, HyperBoost runs for one session with one powered Razer Laptop Cooling Pad. It changes both devices. It cannot start from a saved profile, at sign-in or when a game gains focus.

For the laptop’s own CPU Boost preset, choose **Performance > Plugged In > Custom > CPU > Boost** on models that offer it. That preset works without a pad.

## Start and stop

1. Connect the recommended laptop adapter. Connect one pad to external power and directly to the laptop by USB. Turn the pad on and keep its air path clear. Close other fan controllers.
2. Stop other fan rules and set the laptop fans to automatic. Turn off Max fan if it is on. Open **Performance** on the laptop and read the current settings.
3. Choose **Start HyperBoost…** and review the confirmation. Leave UnSynapsed running. The displayed pad RPM is the requested speed. The app cannot measure actual rotation.
4. Choose **Stop HyperBoost** before disconnecting. The app checks that the Blade has left the mode before reducing pad cooling. It tries to restore the earlier automatic mode if power permits and otherwise requests Balanced. It leaves outside changes alone.

If the app or a device stops unexpectedly, read both devices again. Check that the laptop has left HyperBoost and select Balanced with automatic fans if needed. Check the pad speed separately. Recovery needs both devices to respond.

## Compatibility checks

Expand **HyperBoost checks** in Performance to see the laptop power, fan mode and USB connections. **Unverified** means the app still needs a reading. Opening the list leaves both devices alone. After confirmation the worker checks the firmware and GPU, pad power, speed and accessory list. It verifies the cooling target and registration before changing the laptop mode. If a check fails, review the last verified step and the reason. A pad already managed elsewhere remains with its current controller.

The app checks the live system controller, laptop GPU, adapter, fan mode, pad power and pad identity. Disconnecting either device cancels a pending confirmation, even if you reconnect it to the same port. The firmware minimum below is the four-byte extended controller version reported by the device. BIOS and installer versions use different numbering.

| Blade 16 | Model prefix | USB PID | Laptop GPU family | Minimum controller version |
| --- | --- | --- | --- | --- |
| 2023 | RZ09-0483 | 029F | RTX 4060, 4070, 4080, 4090 | 1.5.0.0 |
| 2024 | RZ09-0510 | 02B7 | RTX 4060, 4070, 4080, 4090 | 1.3.0.0 |
| 2025 | RZ09-0528 | 02C6 | RTX 5080, 5090 | 1.8.0.0 |
| 2026 | RZ09-0581 | 02E0 | RTX 5070 Ti, 5080, 5090 | 0.2.0.0 |

Compare the [Blade model prefix](https://mysupport.razer.com/app/answers/detail/a_id/5481) with the controller in `--inventory`. A replacement keyboard board can report a different generation. If a system or board field identifies another Blade 16 generation, UnSynapsed blocks HyperBoost before changing either device. Some boards report only a generic name, so the check cannot detect every modification. Avoid HyperBoost on mixed-generation builds. Multimedia keys work independently of this check.

The combinations follow [Razer’s HyperBoost requirements](https://www.razer.com/technology/razer-hyperboost). Firmware checks and temperature thresholds follow each model’s Synapse controller definition. The first three generations also exclude system SKU variants with R, S, 5 or 6 in position ten. The app checks [NVIDIA laptop PCI IDs](https://github.com/NVIDIA/open-gpu-kernel-modules#compatible-gpus) independently. Multiple discrete NVIDIA adapters, mixed-generation parts and modified firmware can prevent identification.

## Behavior and limits

The pad uses its live fan target. Its saved presets stay unchanged. The app verifies external power, the physical switch and the current target before changing it. It registers the pad with the laptop only after verifying cooling. It rejects unknown accessory lists. The laptop keeps automatic control of its own fans. UnSynapsed does not program clock offsets or flash firmware.

UnSynapsed checks the temperatures once a second. The hotter request determines the pad target. Both sensors must cool below their return thresholds to drop a level. A gap of five seconds or more, loss of power or a conflicting change ends the session.

**2,400 RPM is the app’s highest automatic target.** The pad accepts up to 2,700 RPM. The [pad middleware](https://apps.razer.com/synapse/products/3907/mw/manifest.json) can request that eighth step on a hot system. UnSynapsed keeps its seven steps while the physical return and sensor-loss behavior are unverified. If either temperature is missing or invalid, the app requests 2,400 RPM. It preserves any higher target already in effect until both sensors allow a lower step. On Windows, a missing CPU temperature provider can keep the pad at this target.

Simulated controller tests cover the protocol and recovery. They cannot establish performance gains or validate a modified laptop.
