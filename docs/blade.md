# Blade performance and display

[User guide](guide.md) · [HyperBoost](hyperboost.md)

Read **Performance** after connecting or disconnecting the power adapter. **On device** shows the current bank. A profile can contain different settings for **Plugged In** and **On Battery**. **Follow power changes** uses both banks after confirmation. A profile import never starts that session.

## Custom processor presets

On controllers 02C5, 02C6 and 02E0 only one processor can use High at a time. To switch from GPU High to CPU High, lower the GPU first. Follow power changes checks each step on the controller. If a read fails, refresh to see the actual pair before trying again.

If both processors already report High, you can lower either one. A conflicting pair in an older profile is ignored. The rest of the power settings stay available. CPU Boost on other supported controllers is independent of GPU High and of the cooling pad.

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
