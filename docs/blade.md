# Blade performance and display

[User guide](guide.md) · [HyperBoost](hyperboost.md)

Read **Performance** after connecting or disconnecting the power adapter. **On device** shows the current bank. A profile can contain different settings for **Plugged In** and **On Battery**. **Follow power changes** uses both banks after confirmation. A profile import never starts that session.

## Check the controls for your model

In the offline `--audit-catalog` report, the `blade` object lists each mode’s availability on AC and battery. CPU and GPU labels belong to that mode. Manual fan settings apply on AC only. The report describes compiled support. The current adapter, panel, firmware and fan readings determine which actions are available.

A `charge_limits_percent` list indicates Battery Health Optimizer support, with limits from 50% through 80% in 5% steps. When `one_full_charge` is true, you can allow a single charge to 100%. An unreadable override leaves the confirmed limit visible and read-only. Read controls again before editing.

On 029F, 02A0, 02B6–02B8, 02C5–02C7, 02E0 and 02E1, the **Battery** card can also show a compatibility warning from the laptop controller. Contact Razer Support for help identifying the battery. The warning is separate from the result of a charge limit change. Its absence does not verify a battery.

## ICC profiles and panel presets

**Display > Laptop Color Profile** lists the active ICC profile independently of the panel preset. A profile named `Native.icm` identifies a file. The factory gamut setting can be different. Native, DCI-P3, sRGB, Rec. 709, Adobe RGB and Custom selections depend on the panel and its calibration software. The app does not load the manufacturer's calibration component, so it reports the panel preset as unavailable. Factory and user CSV files remain calibration reports.

Windows reports the [default ICC association](https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-colorprofilegetdisplaydefault) for the selected display. When available, the OS color mode identifies SDR, wide-color SDR or HDR. These require different [ICC association rules](https://learn.microsoft.com/en-us/windows/win32/wcs/advanced-color-icc-profiles). An older Windows version may report only Advanced Color. Only standard mode with per-user associations allows editing. Linux uses the active display’s colord association where available.

After a change, UnSynapsed checks the display and the active profile again. If the display disappears during confirmation, it briefly waits for the same display. It restores the previous profile only if the new selection and the list of associations are still unchanged. Check system color settings if the display stays disconnected or another app changes the associations.

## Refresh rate at the current resolution

**OS refresh rates** shows what the operating system reports. A matching [Blade product number](https://mysupport.razer.com/app/answers/detail/a_id/5481/kw/Number) and the panel code in the system SKU can narrow the choices. A missing or unrecognized SKU leaves the OS list unchanged. A choice always requires a matching OS mode. The app shows fractional rates such as 59.94 Hz as reported.

| USB controller | Product prefix | Panel code and permitted rates in Hz |
| --- | --- | --- |
| 029E | RZ09-0485Y, RZ09-0485Z | C (60, 360), D (60, 240), F (60, 144) |
| 02B6, 02B7 | RZ09-0508, RZ09-0510 | J, M or N (60, 120, 240) |
| 02C5 | RZ09-0530 | J (120, 240), N (60, 240), M or S (60, 120) |
| 02C6, 02E0 | RZ09-0528, RZ09-0581 | J or M (120, 240), N (60, 240) |
| 02C7, 02E1 | RZ09-0529, RZ09-0582 | J or M (120, 240), N (60, 120, 240) |

On 02B8 (RZ09-0509), the app identifies the panel variant’s rate if the OS offers it. K indicates 300 Hz, M or P 200 Hz, and R 240 Hz. The other OS choices stay available.

**Keep** accepts the preview. Otherwise UnSynapsed restores the original rate after 15 seconds on the same display. The battery rule needs a supported 60 Hz mode and a higher desktop rate. Neither previewing a rate nor reading the SKU selects a new native resolution or GPU mode.

### Panel firmware

On 02B7, 02C5–02C7, 02E0 and 02E1, **Laptop Display** can identify a BOE panel when both the system SKU and the active built-in display match. Windows supplies the [display path and EDID identifiers](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_target_device_name). Linux uses the active connector’s EDID. Mirrored or ambiguous displays cannot supply this guidance.

Check with Razer Support for your particular unit. The [vendor’s panel notice](https://apps.razer.com/synapse/products/711/mw/6737.c63928b0e4fd1b7673b4.js) also depends on serial number ranges and a separate update tool. UnSynapsed does not check those ranges or infer panel firmware from the BIOS, embedded controller or USB version. Detecting a BOE panel alone gives no indication that an update is needed.

## Mini LED local dimming

On controllers 02B7, 02B8, 02C5, 02C6 and 02E0, open **Display > Local Dimming** and read controls. A supported Mini LED panel offers Enabled and Disabled. Connect AC power and confirm the change to apply it across all profiles. UnSynapsed checks the shared power settings before and after changing only the dimming bit. If a read fails or a power setting changes, read controls again.

A Mini LED panel can support local dimming alone. On Blade 18 (2024, 02B8), use the normal OS refresh-rate selector. This switch does not change the panel’s native mode or restart the computer.

## Laptop shortcuts

On Windows or Linux, read controls and open **Customize > Laptop shortcuts**. Choose **Start** and review the session. The supported controller IDs are 028A–028C, 029D–02A0, 02B6–02B8, 02C5–02C7 and 02E0–02E1. **Stop** ends the session. Sleep, disconnection or closing the app also ends it. A new session needs confirmation.

The card shows confirmed operating system or controller changes, including the performance preset, refresh rate and touchpad setting. Depending on the controller it also follows one full charge, vapor chamber lighting, Gaming Mode and Function Key Primary. The initial reading is silent. When desktop notifications are enabled, changes close together share a notice.

On 02C5–02C7, 02E0 and 02E1 you can also select **Show speaker and microphone mute status on the keyboard** before starting. This reads the default endpoints’ mute flags. It opens no audio stream and never mutes or unmutes anything. On 02C7 and 02E1 the touchpad indicator follows a definite enabled or disabled state. Allow UnSynapsed to manage lighting to use the indicators. A missing reading leaves that indicator alone.

UnSynapsed checks for changes every two seconds. Supported private key reports and Windows mute events can bring a check forward. The [Blade mapping handler](https://apps.razer.com/synapse/products/711/mw/6737.c63928b0e4fd1b7673b4.js) also accepts software events for shifted letter keys. Their labels alone cannot identify a physical key report. UnSynapsed leaves ordinary typing, existing assignments and firmware shortcuts untouched. A shortcut requiring a vendor mapping service may still have no effect. Use the corresponding settings card to make the change manually.

## Blade 16 Lamborghini Edition

On the 2023 Blade 16 (029F), read controls and open **Lighting**. **Lamborghini Edition · Orange keyboard** appears only for the matching RZ09-0483 system SKU and US keyboard layout. The [edition check](https://apps.razer.com/synapse/products/671/mw/main.61f6099cd5c1509443d9.js) uses the N marker in position 12 for virtual edition 131. Its [lighting map](https://apps.razer.com/synapse/products/671/mw/lighting-manifests/DeviceManifest_671_131.json) matches the standard 6 × 16 US backlight.

[Synapse’s lighting engine](https://apps.razer.com/synapse/lighting-engine/static/js/main.501f0f6f.js) converts the [edition’s orange](https://www.razer.com/newsroom/product-news/presenting-the-razer-blade-16-x-automobili-lamborghini-edition-supercar-excellence-meets-gaming-dominance) to static `#FF2300`. UnSynapsed uses that RGB value for the temporary 6 × 16 keyboard frame. Review the color before sending it. The lid, brightness and profiles stay unchanged. The keyboard acknowledges each row but cannot confirm the visible color. Sleep or reconnect may clear it. Choose another keyboard effect to replace it.

## Startup animation

After reading controls, look under **Lighting > Startup animation**. The laptop must report a compatible controller version and a readable switch. The minimum versions are 1.03.00 for 02C5, 1.08.00 for 02C6 and 1.06.00 for 02C7. The 02E0 and 02E1 controllers have no minimum, but still need both readings.

Connect AC power, select **Enabled** or **Disabled** and confirm. The laptop stores this lighting preference across profiles. Starting UnSynapsed with the desktop is a separate preference. After a restart, wake or interrupted change, read controls again to check the current setting. UnSynapsed never replays the change on reconnect.

The switch follows the conditional [Lighting panel](https://apps.razer.com/synapse/products/710/ui/static/js/9742.bdf5bf98.chunk.js) and [controller version check](https://apps.razer.com/synapse/products/710/mw/6737.0da91f387f48effdc863.js) for the corresponding model.

## Custom processor presets

Under **Performance > Plugged In > Custom**, choose CPU and GPU levels separately. Each change requires a fresh reading on AC. All 27 Custom controllers offer Low, Medium and High. The last available preset depends on the controller.

| Controller ID | CPU | GPU |
| --- | --- | --- |
| 0234, 0245, 024B–024D, 0256 | High | High |
| 0253, 026D, 026E, 0270, 0276, 0279, 028A–028C, 029D–02A0, 02B6–02B8 | Boost | High |
| 02C5, 02C6, 02E0 | High | High |
| 02C7, 02E1 | Max | Max |

The app leaves voltage, custom power limits and clock adjustments to their existing owner. A nonstandard processor level on the controller blocks individual changes and stays out of imported profiles and power following.

An older profile without CPU and GPU levels leaves them unchanged. Switch to Custom and read controls before editing a level. You can keep using a profile saved at High or below. Before downgrading to a release without Max support, change both levels to High or lower and save a new copy of the profile.

On controllers 02C5, 02C6 and 02E0 only one processor can use High at a time. To switch from GPU High to CPU High, lower the GPU first. Follow power changes checks each step on the controller. If a read fails, refresh to see the actual pair before trying again.

If both processors already report High, you can lower either one. A conflicting pair in an older profile is ignored. The rest of the power settings stay available. CPU Boost on other supported controllers is independent of GPU High and of the cooling pad.

## Fan control and battery-only settings

Use **Plugged In** for a fixed speed or curve. UnSynapsed checks the actual power source, adapter and controller limits before applying a target. Some [Balanced panels](https://apps.razer.com/synapse/products/736/ui/static/js/7934.f11fee6c.chunk.js) can show a fixed-speed choice on battery. The available on-battery readings do not establish a safe manual range for that bank, so UnSynapsed keeps automatic cooling on battery.

For curves, the controller must report separate CPU and GPU fans. On Windows, CPU temperature requires a running local LibreHardwareMonitor WMI provider. GPU temperature comes from Windows. On Linux, check the corresponding local hwmon sensors. With **CPU and GPU**, both readings are required. UnSynapsed compares the CPU fan target from each graph and uses the whole pair from the graph with the higher CPU target. The CPU graph wins a tie.

An unavailable or stale selected temperature cannot establish a safe target. A reading at the graph limit also ends the curve. UnSynapsed requests automatic control for fans it still manages. If it cannot confirm that change, check the current fan mode before restarting a curve. [HyperBoost](hyperboost.md) has its own sensor-loss policy.

On 028C, **On Battery** shows [CPU Boost](https://apps.razer.com/synapse/products/652/ui/static/js/main.ca1e43bb.js) when Balanced is active and the laptop is running on battery. The reading is separate from the CPU level under Custom. The [controller operation](https://apps.razer.com/synapse/products/652/mw/6737.4b526d5a88f50676de59.js) writes a whole byte shared with other settings, so UnSynapsed shows this status as read-only. On 029D–02A0 and 02B6–02B8, a verified Max fan override can be turned off in Custom on sufficient AC power. The app does not start the override.

## Battery Saver

The 2025 models below need the matching [Blade model number](https://mysupport.razer.com/app/answers/detail/a_id/5481) and installed firmware. The numbers are minimum versions from the Battery Saver settings in the [Blade 14](https://apps.razer.com/synapse/products/709/mw/manifest.json), [Blade 16](https://apps.razer.com/synapse/products/710/mw/manifest.json) and [Blade 18](https://apps.razer.com/synapse/products/711/mw/manifest.json) middleware.

| Blade | Model prefix | USB ID | BIOS | Embedded controller | Laptop GPU and video BIOS |
| --- | --- | --- | --- | --- | --- |
| 14 | RZ09-0530 | 02C5 | 1.06 | 1.03 | No graphics firmware minimum |
| 16 | RZ09-0528 | 02C6 | 2.02 | 1.09 | RTX 5080 at 98.03.5C.40.16 or RTX 5090 at 98.03.5C.40.15 |
| 18 | RZ09-0529 | 02C7 | 4.01 | 1.06 | RTX 5070 at 98.05.31.00.50, RTX 5080 at 98.03.5C.40.26 or RTX 5090 at 98.03.5C.40.25 |

UnSynapsed checks these locally. On Windows it reads [SMBIOS](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemfirmwaretable) and the [graphics adapter BIOS](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_gpuversion). Linux uses DMI fields under `/sys/class/dmi/id` and the [NVIDIA driver’s GPU information](https://download.nvidia.com/XFree86/Linux-x86_64/495.46/README/procinterface.html) at the same PCI address. The GPU must match one [NVIDIA laptop PCI ID](https://github.com/NVIDIA/open-gpu-kernel-modules#compatible-gpus). Multiple NVIDIA graphics adapters, an unlisted variant or a missing component reading can leave Battery Saver unavailable.

You can still read the active mode and return to **Balanced**. A saved Battery Saver selection stays in the profile. If the check fails, select **On Battery > Balanced** before starting Follow power changes. The firmware version shown for the USB controller and the latest available download cannot confirm the installed component versions.

## Listen to an EQ profile

On a [supported Blade](https://mysupport.razer.com/app/answers/detail/a_id/5481) from 2024–2026, open **Sound > Audio Equalizer**. **Standard** uses the seven speaker bands from 250 Hz to 16 kHz. **Headphones** uses ten bands from 31 Hz to 16 kHz on the analog headphone jack. Choose **Local audio processing** and refresh devices. Select an independent source and the matching output, then start monitoring. Keep levels low. The source can still be heard separately. UnSynapsed leaves your default output alone.

This session processes only the selected source. A flat stereo curve passes through at unity gain with peak protection. Switching outputs stops monitoring. The audio port must match the laptop model and selected curve when you start again. The independent **Settings > Audio** session cannot run at the same time.

On Windows, UnSynapsed checks the [endpoint form factor](https://learn.microsoft.com/windows/win32/coreaudio/pkey-audioendpoint-formfactor) and the [physical connector](https://learn.microsoft.com/windows/win32/api/devicetopology/nn-devicetopology-iksjackdescription) on an HD Audio adapter. An integrated speaker and a headphone jack sharing an indistinguishable endpoint are ineligible. On Linux, this path requires a PulseAudio or PipeWire Pulse server reporting an active analog port on a PCI sound card. An unknown, ambiguous or virtual port stays unavailable. The output name alone cannot identify a speaker.
