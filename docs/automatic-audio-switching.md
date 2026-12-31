# Automatic audio device switching (Windows, Linux and macOS beta)

In the primary window, open **Settings → Audio → Audio devices**. Playback and
Microphone are independent. Add the endpoints while the operating system lists them as
active, use the arrows on each priority row to order them from highest to
lowest priority, then turn on Automatic for the desired direction. The initial setting is off. Choices are saved on
this computer; no profile or device firmware is changed.

- A known wireless audio receiver uses the existing scoped link-status read
  to distinguish a connected headset from an asleep one when its OS endpoint
  can be associated with the supported receiver PID. Unknown, stale or
  ambiguous receiver status does not authorize a fallback or a switch.
- Corsair HS80 MAX Wireless (USB dongle 1B1C:0A97): the Windows endpoint
  adapter must match the exact USB identity and physical container of a
  single HID control collection. The optional probe reads dongle PID and
  the documented subdevice bitmap, and verifies a present child using live
  battery data. Unknown replies, ambiguous interfaces and I/O errors never
  imply a disconnect. A saved HS80 rule does not fall back to OS-only
  detection when the adapter identity cannot be resolved. This protocol
  implementation is experimental; the bitmap's behavior while the headset
  is asleep or powered off must be verified on actual hardware.
  Linux and macOS do not run this Windows HID probe. A recognized HS80 MAX
  receiver is marked Unknown and is not an automatic switch target. Linux
  checks ALSA USB identity; macOS checks the USB model UID. A recognizable
  HS80 MAX endpoint name is also a precautionary exclusion, not proof of
  physical identity. A renamed endpoint without exposed receiver identity
  may still be treated as an ordinary OS endpoint.
- Other endpoints (including non-Razer USB, Bluetooth and analog devices)
  are eligible when the OS reports the selected endpoint as available. This
  does not measure sound, prove headset power state, or establish whether a
  person is wearing a headset.
- The first eligible endpoint wins after two matching observations about two
  seconds apart. A disconnected endpoint is skipped. A verified switch is
  followed by a four-second cooldown. No available rule means no change.
- A manual default change away from a still-available endpoint pauses that
  direction until the first eligible rule changes. Check again re-arms a
  paused direction. The OS may also switch defaults; this beta uses
  observed endpoint state rather than attributing changes to a specific app.
- Only the existing system default-audio routing is used. It preserves
  separately configured communications roles on Windows. Linux uses the
  existing local PulseAudio or PipeWire/WirePlumber backend and macOS uses
  CoreAudio. Disabling the feature or exiting leaves the last system default
  in place. The normal OS sound settings remain available for recovery.
- The feature runs only in the primary app, including while it is in the
  tray. It pauses writes during Stream Mixer, surround, system audio routing
  and Linux per-app processing sessions. No
  audio samples, raw OS endpoint IDs or device firmware are stored.
- HS80 protocol reads send only documented GET reports. No EQ, lighting,
  pairing, firmware, or other headset settings are modified.

The OS endpoint must expose a stable identity; a reinstalled driver or new
Bluetooth pairing may create a different endpoint and require re-adding it.
When no current system default exists, the shared audio backend cannot
route until the OS has a default again. Linux requires the existing local
audio service and its tools (pactl, or pw-dump and wpctl for native PipeWire).
The same settings and routing policy are used on all three platforms; the
Linux and macOS ports need native build and physical-device validation.

## Gaming Mode override (desktop beta)

In the separate **Gaming Mode** card below **Audio devices**, enable the audio
override with the master switch and select the allowed playback and microphone
endpoints from each normal priority list. Turning the master
switch off retains both direction selections and leaves the current system
default alone, just like disabling a gaming direction. Older preferences
retain their existing per-direction opt-in. A direction with no gaming rules continues running its
normal priority policy. The mode is based on a fresh native Gaming Mode
indicator or an active software shortcut-blocking session, not a saved draft
or the mere presence of a game process. Multiple connected native indicators
are combined with OR; an unreadable indicator with no confirmed active mode
pauses gaming-enabled directions until the state is known.

Open **Settings > Devices > Gaming Mode** to edit the global **Fullscreen
exceptions (all devices)** list, even without a connected keyboard. Paste
or type one entry per line and select **Save changes**. For application
names, use the same identity as the existing fullscreen detector:

- Windows: executable filename, such as `chrome.exe`.
- Linux X11: the window class (second string of `WM_CLASS`, for example
  `firefox`; inspect with `xprop WM_CLASS`).
- Linux Wayland: the executable filename reported by the existing focus
  provider, such as `firefox`. The compositor or focus helper must report
  fullscreen and application identity.
- macOS: the process name, such as `Safari`, not the `.app` bundle path.
  Fullscreen detection requires existing Accessibility permission.

Application names match case-insensitively. A name without a wildcard
matches exactly; `*` matches zero or more characters within the name (for
example, `steamwebhelper.exe*`). An absolute local folder path excludes its
entire subtree, with or without a trailing separator and `*`. For example,
`E:\Games\*` and `E:\Games` are equivalent, and `E:\*` covers the drive.
On Linux and macOS, **Add folder** can also insert a path into the editor.
Only trailing folder wildcards are supported; arbitrary path globs are not.
Blank lines and duplicates are ignored; invalid lines or more than 128 unique
entries prevent saving the draft.

The program's observed executable path, not its working directory, is
compared at runtime; there is no directory scan. Windows drive paths are
case-insensitive; Linux and macOS paths use case-sensitive comparison.
If a folder rule is enabled and the desktop cannot establish an absolute
executable path, automatic fullscreen Gaming Mode and Smart Polling are
not activated. Wayland requires a focus provider that reports the program
path. Folder rules for a different platform are retained but inactive.

The list is saved locally and shared by all device profiles. A matched foreground application does not activate
fullscreen Gaming Mode, including when switching away from an active game.
Smart Polling also uses the shared fullscreen exceptions, independently of
keyboard Gaming Mode. Manual Gaming Mode and Linked Games remain independent.
The audio override continues following the confirmed Gaming Mode state.

**Restore previous settings** is selected by default. Select **Keep** to retain
the game audio defaults when Gaming Mode ends. The pre-game default is held in memory
only. Restoration requires a current default last confirmed as changed by
this feature, two matching readbacks and an available previous endpoint.
An uncertain previous endpoint delays restoration, a missing endpoint is
skipped, and a manual change or an ambiguous write prevents restoration.
After keeping or restoring, normal routing honors that choice until the
highest eligible normal rule changes or Check again is pressed. Disabling a
gaming direction during a session leaves its current default alone.
Restarting or exiting does not restore an in-memory gaming session.

## Patch base

104-1 is incremental over the Build103 UI snapshot after the 103-8 layout
changes. It enables the existing two audio cards and routing policy across
supported desktop platforms without changing the saved preference schema.


This standalone feature patch is based on `remesis/UnSynapsed` commit
`76d3bb67fb98272822511c0c5309a8660a8c0e81`. Start a new branch at that commit;
extract the ZIP at the repository root. Version 2 includes all version 1
files and can be extracted over version 1 on that same branch. Do not copy these complete files
onto the Build100 UI or V4 screen-saver branches. Version 3 is an incremental
ZIP for version 2 on the automatic audio switching branch; it contains only
the changed files. Run cargo fmt after extracting.

## Test checklist

Run offline regression tests before trying physical equipment:

```powershell
cargo fmt --all
cargo test -p unsynapsed-engine --lib --locked automatic
cargo test -p unsynapsed --locked automatic_audio
cargo clippy --locked --all-targets -- -D warnings
cargo build -p unsynapsed --locked
```

Then use two disposable playback endpoints with the current defaults noted.
Test enabling, disconnecting, reconnecting, manual switching, disabling,
restarting and tray operation. Repeat independently for the microphone.
Try a supported wireless receiver with the USB receiver left attached
while the headset is powered off and on. Restore your original OS
sound defaults after testing. The version 2 HS80 power-off/on fallback was reported working on the user's
Windows device. The gaming override needs its own physical test: enable normal
and gaming rules, toggle the actual device Gaming Mode, verify playback and
capture, repeat with restore disabled, and try a manual OS default
change while gaming. Check for no change on an unknown indicator. For Linux, repeat with PulseAudio/PipeWire-Pulse and native PipeWire;
for macOS, repeat with CoreAudio input and output devices. Confirm that a
recognized HS80 MAX receiver remains Unknown and is not selected
automatically. Run the existing UI and policy tests on all three platforms.
No native Linux/macOS build or hardware test was performed for 104-1.

## HS80 MAX protocol references

- [BrokeSkill/hs80-max-control](https://github.com/BrokeSkill/hs80-max-control)
  documents the live battery GET and Windows HID interface.
- [ToastKiste21/corsair-hs80-max-re: Bragi protocol](https://github.com/ToastKiste21/corsair-hs80-max-re/blob/master/docs/bragi_protocol.md)
  documents the root/child IDs, response format and subdevice bitmap.
- See [third-party notice](hs80-protocol-notice.txt). No vendor binary code,
  firmware, audio prompts, art, or third-party application UI is included.

With no other software accessing the dongle, test the HS80 MAX receiver
while the headset is on, powered off, and on again. If the bitmap stays
present with a failed battery read, status deliberately remains Unknown
rather than forcing an unsafe fallback. Test both playback and capture,
and restore the previous OS default endpoints after the test.
