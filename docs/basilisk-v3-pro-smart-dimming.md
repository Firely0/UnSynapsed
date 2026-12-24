# Original Basilisk V3 Pro (30K) — experimental Smart Dimming

Owner-reported tests, 2026-12-24. Not a vendor specification.

USB VID/PID 1532:00AA; Mouse Dock Pro 1532:00A4, firmware 2.1.0.0, paired PID 00AB. Active slot 1. Transaction 1F, class 07, GET 93, SET 13, payload length 3.

| Setting | USB GET | Dock GET |
| --- | --- | --- |
| Before | 01 00 01 | 01 00 01 |
| 0% | 01 01 02 | 01 01 02 |
| 25% | 01 01 01 | 01 01 01 |
| 50% | 01 01 00 | 01 01 00 |
| Restored | 01 00 01 | 01 00 01 |

All SET values matched GET. HID handle closed during observations, no movement monitoring by the test program. Dock: LEDs off during movement at 0%, return approximately 3–4 seconds after stopping; both other levels reduce brightness, exact ratios not measured. USB: no physical dimming observed despite successful readback. Standalone receiver and Bluetooth untested. Logs do not independently verify whether other applications were closed.

The Base69 integration adds experimental production controls; the observations above apply only to the tested original Basilisk V3 Pro routes, not every model enabled by the catalog. Production integration has not been hardware-tested. The example is copied from the previously executed Base68 test; compilation on Base69 is not verified. Close both applications before testing; keep the same device and profile. Use `cargo run -p unsynapsed-engine --example v3_pro_smart_dimming_complete -- dock test` (or `usb test`). If restoration fails, retain the recovery file and use `restore` instead of `test` on the same route and profile.
