# USB audio connections

In **Devices & Modules**, open the connection with the matching four-digit USB product ID. All IDs here use vendor `1532`. Some headsets expose a receiver and a charging cable at the same time. The cable cannot take the place of the receiver.

- **System audio** changes the selected operating system channel. If the device has multiple channels, choose one first. Only active endpoints on the selected USB adapter qualify. Changing the system default, recording audio and opening a microphone monitor are separate operations.
- **Mic** on Windows and 64-bit Linux can offer physical capture controls. A descriptor identifies a candidate. Windows must report [hardware support for the individual field](https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nf-endpointvolume-iaudioendpointvolume-queryhardwaresupport). Linux must expose a unique, writable USB capture mixer control. The app checks the current reading again before writing and verifies the result.
- On Windows the physical capture controls take precedence. Linux can also expose a separate system fader. On macOS only the system channels are available for these adapters.
- The standalone mixer and these new capture controls have no profile restore. Reconnect and refresh if the endpoint or its level changed. The app never selects an unrelated default device.

## Moving microphone profiles

On USB Sound Card (`0529`), Kraken V3 Pro (`052D`) and Hammerhead V3 (`058C`), open **Mic** and check the control heading.

- **USB microphone** changes the device. A saved gain or mute here belongs to the specific connection.
- **System audio** names the operating system input. The profile stores its volume, plus its mute setting on `052D` and `058C`. Imported microphone levels stay here. Use the restore button beside the chosen input to apply a saved value.

On Windows, a hardware-backed field appears only under **USB microphone**. If there is no separate software fader, its saved system value stays in the profile for use elsewhere. Linux mixers can link the controls. Recheck the live value after changing one. On platforms without USB controls, the backup preview counts the physical settings it skips and retains the system preferences.

## Seiren Emote

Choose `0524` for microphone or headphone audio. Choose `0F1B` for **Lighting** and the 8 × 8 display. Saved Emote pictures stay with the display. Older exported microphone settings under `0F1B` remain inactive.

Under **Imported Seiren Emote levels** on the display page, import a Synapse 4 profile to keep its named microphone and playback percentages and switches. These values also appear for comparison on the `0524` audio page. Check the selected adapter and channel and adjust them manually. Synapse’s percentages and the USB volume steps can differ. Importing or switching a profile never changes a live level or unmutes a microphone.

Two independent [USB inventories](https://github.com/openrazer/openrazer/issues/1669) [show the split](https://github.com/openrazer/openrazer/issues/2389). The only HID interface on the display is numbered 0 in both reports. The [OpenRGB product table](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerDevices.h) and [collection registration](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerControllerDetect.cpp) identify `0F1B` and consumer control usage `0C:01`. The existing Razer middleware selector 5 remains accepted for that same collection. Linux's optional audio rule targets interface 0. No display permission or lighting command is assigned to `0524`.

## Capture evidence

The first column links to USB descriptors. The path starts at the microphone or headset input, passes through the capture feature unit (FU) and ends at the USB streaming output. Numbers in the path are decimal. The controls below must still pass the live checks above. Descriptor evidence does not establish a successful hardware test.

| USB ID | Device | Capture path | Candidate hardware fields |
| --- | --- | --- | --- |
| [001B] | Banshee | 1 → FU 2 → 3 | Mute and volume |
| [0502] | Kraken USB | 2 → FU 10 → 7 | Mute and volume |
| [0503] and [0508] | Seiren and Seiren Pro | 3 → FU 13 → 8 | Mute and volume |
| [050F] | ManO'War 7.1 | 1 → FU 2 → selector 15 → 3 | Mute and volume |
| [0511] | [Seiren X](https://github.com/openrazer/openrazer/issues/1058) | 2 → FU 10 → selector 8 → 7 | Mute and volume |
| [0512] | [USB Audio Enhancer][0512-name] | 2 → FU 10 → selector 8 → 7 | Mute and volume |
| [0514] | Electra V2 USB | 1 → FU 2 → 3 | Mute and volume |
| [0516] | Seiren Elite | 6 → FU 26 → 8 | Mute only. FU 27 serves the monitor path. |
| [0524](https://github.com/openrazer/openrazer/issues/2389) | Seiren Emote | 2 → FU 10 → selector 8 → 7 | Mute and volume |
| [0531] | Seiren Mini | 2 → FU 10 → 7 | Mute and volume |
| [0536] | Barracuda X | 6 → FU 3 → 7 | Volume only. FU 2 mutes playback. |
| [053D] | USB Audio | 7 → FU 19 → 13 | Mute and volume. No retail model inferred. |
| [0544](https://github.com/openrazer/openrazer/issues/2332) | Kaira Pro 2.4 | 1 → FU 2 → 3 | Mute and volume |
| [054E] | Barracuda X | 1 → FU 2 → 3 | Mute and volume |
| [0552](https://github.com/openrazer/openrazer/issues/2649) | Barracuda X 2.4 | 4 → FU 5 → 6 | Mute and volume |
| [0A02] | ManO'War | 6 → FU 3 → 7 | Mute and volume |
| [0A3A](https://github.com/openrazer/openrazer/issues/2302) | Hammerhead HyperSpeed 2.4 | 1 → FU 2 → 3 | Mute and volume |
| [0E01] | [Stargazer microphone array][0E01-name] | 1 → FU 2 → 3 | Mute and volume. Capture only, with no video preview. |
| [1507](https://github.com/openrazer/openrazer/issues/2467) | Hammerhead Pro HyperSpeed 2.4 | 1 → FU 2 → 3 | Mute and volume |

For USB Audio 1.0 the low two control bits represent mute and volume. Some units put mute on the master and volume on individual channels. The USB Audio 2.0 descriptors for `0503`, `0508` and `053D` explicitly mark master mute and per-channel volume read/write.

On Linux the [USB mixer driver](https://github.com/torvalds/linux/blob/master/sound/usb/mixer.c) builds a control name from the terminal type and stream direction. Only `050F`, `0514` and `0A02` use the `0402` headset input in this capture list. Their additional ALSA labels are `Headset Capture Volume` and `Headset Capture Switch`. Multiple candidate fields disable the edit.

The [Seiren](https://dl.razerzone.com/master-guides/Seir%C4%93n/Seir%C4%93nOMG-ENG.pdf#page=7) and [Seiren Pro](https://dl.razerzone.com/master-guides/Seir%C4%93nPro/Seir%C4%93nProOMG-ENG.pdf#page=7) guides describe the headphone jack as a recording monitor. The app offers capture only for these and for the Seiren Mini, which has no playback stream.

## System channels and identification

Razer Synapse Configuration Data `3.5.0930.091604`, file `Synapse2Devices.xml`, identifies `002C`, `0502`, `0503`, `0507`, `0508`, `050D`, `050F`, `0514`, `0A02` and `0F03`. The app uses the [USB ID list](https://github.com/usbids/usbids/blob/master/usb.ids) and the linked device reports for additional identities.

- [Megalodon][000E] and [Hammerhead USB-C ANC][0522-name] have USB playback and capture streams. [The Hammerhead descriptor][0522] places FU 2 on playback. Neither descriptor exposes a capture feature unit.
- [Star Wars The Old Republic Gaming Headset](https://dl.razerzone.com/master-guides/SWTOR/SWTORHS-ENG.pdf#page=5) (`002C`), [Kraken USB](https://dl.razerzone.com/master-guides/KrakenUSB/KrakenUSBOMG-ENG.pdf) Crossfire (`0507`) and [Kraken 7.1](https://dl.razerzone.com/master-guides/Kraken71/Kraken71OMG-ENG.pdf) Special Edition (`050D`) can use system channels if the exact USB adapter exposes them. These IDs have no vendor commands enabled. The same picker is available alongside existing Kraken controls on [0501], [0504], `0506` and [0510].
- [Nari Ultimate](https://dl.razerzone.com/master-guides/RazerSynapse3/Razer%20Nari%20Ultimate%20Master%20Guide%20ENG.pdf#page=8) ([051B]), [Nari Essential](https://dl.razerzone.com/master-guides/RazerSynapse3/NARIESSENTIAL-00001310-en.pdf#page=8) ([051F]) and [BlackShark V2 Pro][052E-name] ([052E]) report HID only on these cable IDs. [Nari](https://dl.razerzone.com/master-guides/RazerSynapse3/NARI-00001308-en.pdf#page=6) (`051D`) also uses its USB cable for charging. Select the receiver for headset controls.
- [Tiamat 7.1 V2][0F03] uses [analog audio and USB power](https://dl.razerzone.com/master-guides/RazerSynapse/Tiamat7.1V2-00003843-en.pdf#page=6). No audio or lighting command is registered.
- Razer's `rz0519dev.inf` version `6.2.9200.16549` identifies Kraken ANC V2 as `USB\VID_1532&PID_0519&MI_03`. This HID entry establishes identity only.

[000E]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/ASRock/X570/X570%20Taichi/F89E429A363B/OPENSUSE-20200728/5.7.9-1-DEFAULT/X86_64/B486CC8B6A
[0E01]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS/MS-7883/3806471F0784/UBUNTU-18.04/4.15.0-66-GENERIC/X86_64/227E62B97E
[0E01-name]: https://github.com/linuxhw/HWInfo/blob/master/Desktop/MSI/MS/MS-7883/3806471F0784/UBUNTU-18.04/4.15.0-66-GENERIC/X86_64/227E62B97E
[001B]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Notebook/MSI/GS65/GS65%20Stealth%20Thin%208RE/0EF0673603BB/FEDORA-32/5.6.8-300.FC32.X86_64/X86_64/C3B3575E58
[0501]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/Gigabyte%20Technology/P67/P67A-UD4-B3/D56471188CE9/ROSA-2014.1/4.1.38-NRJ-DESKTOP-2ROSA-X86_64/X86_64/BF84028302
[0502]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Notebook/Dell/G3/G3%203579/A1C5E00592CB/UBUNTU-20.04/5.8.0-59-GENERIC/X86_64/E8247FE520
[0503]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/Gigabyte%20Technology/X99/X99-UD4-CF/7766082993F6/UBUNTU-20.04/5.4.0-47-GENERIC/X86_64/A7C3B5036C
[0504]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS-7/MS-7C37/6C816C4DB50F/ARCH/5.12.10-ARCH1-1/X86_64/74CAA78F3C
[0508]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/Gigabyte%20Technology/Z370/Z370%20AORUS%20Gaming%205/0AFF161DB2EA/KDE-NEON-20.04/5.13.0-40-GENERIC/X86_64/2CFDF9B28A
[050F]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/Intel/X79/X79%20%28INTEL%20Xeon%20E5-Corei7%20DMI2%20-%20C600-C200%20Cipset%20V3.2S1/B515EC376195/ROSA-12.3/5.17.11-GENERIC-2ROSA2021.1-X86_64/X86_64/A8926FCE15
[0510]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS-7/MS-7C56/67D8471CD964/NIXOS-22.11/5.15.95/X86_64/C4F08A9FC3
[0511]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS-7/MS-7A32/E4BD97A9C290/UBUNTU-18.04/5.4.0-60-GENERIC/X86_64/1194B9F0F8
[0512]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/ASUSTek%20Computer/P8Z77-V/P8Z77-V%20LX2/0405ACF444E3/FEDORA-33/5.10.23-200.FC33.X86_64/X86_64/263B6B547E
[0514]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS-7/MS-7B84/562B4C098D85/UBUNTU-18.04/4.15.0-38-GENERIC/X86_64/F83C6E1394
[0516]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/NZXT/N7/N7%20Z370/5D3477C9D5D9/GENTOO-2.7/5.10.52-1-LTS/X86_64/40F0739800
[051B]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Notebook/Razer/Blade/Blade/BE0BBED26EF9/ARCH-ROLLING/5.16.10-XANMOD1-1/X86_64/4B78377A27
[051F]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Notebook/Dell/Precision/Precision%205560/A58F2A399361/LINUXMINT-20.2/5.4.0-84-GENERIC/X86_64/C31C2D637B
[0522]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Notebook/Hewlett-Packard/Laptop/Laptop%2015-db1xxx/BFAE7B0DFE09/MANJARO/5.8.11-1-MANJARO/X86_64/C9CC20FB3E
[052E]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/ASRock/B450M/B450M%20Pro4/D74EA8317372/ZORIN-16/5.11.0-40-GENERIC/X86_64/BB642022A6
[0531]: https://github.com/linuxhw/LsUSB/blob/master/Tablet/Microsoft/Surface/Surface%20Pro%207/540E82A4849B/UBUNTU-21.04/5.13.7-SURFACE/X86_64/91ED6ECC84
[0536]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS-7/MS-7D77/E7F6299EAF45/ARCH-ROLLING/6.1.6-ZEN1-2-ZEN/X86_64/3EB4809E32
[053D]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Notebook/ASUSTek%20Computer/ZenBook/ZenBook%20UX434FL_UX434FL/6666E8EBA9D7/UBUNTU-22.04/5.19.0-42-GENERIC/X86_64/21EF45E81C
[054E]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS-7/MS-7D20/1176E5E1A811/ZORIN-16/5.15.0-52-GENERIC/X86_64/A84DC6F9CB
[0A02]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/NZXT/N7/N7%20Z370/5D3477C9D5D9/GENTOO-2.7/5.10.52-1-LTS/X86_64/40F0739800
[0F03]: https://github.com/linuxhw/LsUSB/blob/3b1ee387e93df2a09ebc82df7a3cd0b2298a5265/Desktop/MSI/MS/MS-7924/63D7CEE834CE/FEDORA-30/5.3.5-200.FC30.X86_64/X86_64/43DB55C893
[0512-name]: https://github.com/linuxhw/HWInfo/blob/master/Desktop/ASUSTek%20Computer/P8Z77-V/P8Z77-V%20LX2/0405ACF444E3/FEDORA-33/5.10.23-200.FC33.X86_64/X86_64/263B6B547E
[0522-name]: https://github.com/linuxhw/HWInfo/blob/master/Notebook/Hewlett-Packard/Laptop/Laptop%2015-db1xxx/BFAE7B0DFE09/MANJARO/5.8.11-1-MANJARO/X86_64/C9CC20FB3E
[052E-name]: https://github.com/linuxhw/HWInfo/blob/master/Desktop/ASRock/B450M/B450M%20Pro4/D74EA8317372/ZORIN-16/5.11.0-40-GENERIC/X86_64/BB642022A6
