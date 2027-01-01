# Original Basilisk V3 Pro (30K) — experimental Smart Dimming

Owner-reported tests, 2026-12-24. Not a vendor specification.

The owner tested slot 1 over USB (`1532:00AA`) and a Mouse Dock Pro (`1532:00A4`, firmware 2.1.0.0, paired PID `00AB`). Both connections used transaction `1F`, class `07`, GET `93`, SET `13` and a three-byte payload.

| Setting | USB GET | Dock GET |
| --- | --- | --- |
| Before | 01 00 01 | 01 00 01 |
| 0% | 01 01 02 | 01 01 02 |
| 25% | 01 01 01 | 01 01 01 |
| 50% | 01 01 00 | 01 01 00 |
| Restored | 01 00 01 | 01 00 01 |

Each value read back correctly. The owner checked the LEDs after closing the HID handle, with no movement monitoring by the test program.

- Through the dock, 0% switched the LEDs off during movement. They came back about 3–4 seconds after movement stopped. Both other levels reduced brightness. The owner did not measure the exact ratios.
- Over USB, the LEDs showed no visible dimming despite successful readback.

The owner did not test the standalone receiver or Bluetooth. The logs cannot independently establish whether other applications were closed.

## How UnSynapsed picks a control

The catalog option `smart-dim` selects the three-byte Smart Illumination Control report. A Lighting panel alone never enables writes. The original Basilisk V3 Pro accepts this report over USB and through the original Mouse Dock Pro in the captures above. UnSynapsed limits this experimental route to those two connections. It does not send these commands through the standalone receiver or Bluetooth.

For the other catalog entries, the device-specific Synapse middleware defines a Smart Dimming preference and the matching command pair. The following models have both in their device modules.

| Model IDs | Models |
| --- | --- |
| 00AF, 00DA | Cobra Pro and Cobra HyperSpeed |
| 00C7, 00D0 | Pro Click V2 Vertical Edition and Pro Click V2 |
| 00CC, 00D6, B00A | Basilisk V3 Pro 35K editions |
| 00D3, 00E2, 00EB | Basilisk Mobile, Basilisk V4 Pro and Basilisk V4 HyperSpeed |
| 00DD | Boomslang 20th Anniversary Edition |

These entries have protocol evidence. Physical dimming and firmware revisions still need confirmation on the individual devices. The Naga V3 Pro uses its existing dedicated editor.

A native edit targets only the active slot. The app checks the receiver route, slot and original value before writing and reads the setting back. An acknowledgement alone cannot confirm success. The [power saving tests](../crates/engine/src/catalog/tests/power_saving.rs) replay the captured levels and cover stale and malformed replies without accessing hardware.

Where live brightness control is available, an existing software motion rule stays editable until turned off. A rejected native read also leaves the software control available. Software dimming responds to desktop pointer movement and needs UnSynapsed running.
