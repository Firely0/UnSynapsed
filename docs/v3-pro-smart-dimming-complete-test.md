# Original Basilisk V3 Pro (30K) native Smart Dimming test

Extract into Base69 workspace. Close Synapse and UnSynapsed including tray processes. Keep the same physical mouse and active profile throughout. Do not disconnect or change profiles. Use static RGB at nonzero brightness. Only USB 1532:00AA and Dock Pro 1532:00A4 / child 00AB are supported.

PowerShell (workspace root):

```powershell
cargo run -p unsynapsed-engine --example v3_pro_smart_dimming_complete -- usb test 2>&1 | Tee-Object smart-dimming-usb.log
cargo run -p unsynapsed-engine --example v3_pro_smart_dimming_complete -- dock test 2>&1 | Tee-Object smart-dimming-dock.log
```

Run separately, with only the intended connection active. Type YES to enable test writes. At each level record stationary/moving/stationary RGB and whether both apps were fully exited. The test closes its HID handle during observations and performs no software dimming. This demonstrates behavior without active host control, not necessarily persistence after power cycling. GET/SET payloads are logged, not full USB packet captures. `read` mode performs no setting writes. Normal completion or ordinary errors attempt verified restoration. If interrupted, disconnected or restore fails, retain the recovery file and reconnect the same device/profile, then run the same command with `restore` instead of `test`. Do not use Ctrl+C during test. Recovery is not guaranteed after forced termination. No build or hardware test of this revised example has been performed.
