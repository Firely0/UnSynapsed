# Automatic audio switching

Under **Settings > Audio > Audio devices**, you can choose which speakers,
headphones or microphone become the system default when a device connects.
Automatic switching is off by default. Playback and microphone settings are
independent.

## Set up a priority list

1. Connect the devices and check that the operating system lists them in its sound settings.
2. Under **Playback**, pick a device and choose **Add**. Add a fallback and use
   the arrows to put your first choice at the top.
3. Turn on **Automatic** for playback. Set up **Microphone** separately if you
   want the default input to follow a priority list too.

For example, put your headset above your speakers. When the headset is
available, the app selects it. When it disconnects, the speakers take over.
An empty list or a list with no available devices leaves the default alone.

Each list holds up to 16 devices. The app saves display names and hashed
endpoint identifiers on this computer. The lists apply across profiles and
numbered device editors. You can close the window and keep UnSynapsed running
in the tray. Turning off **Automatic** or exiting leaves the current default
in place. Use your system sound settings to change it.

## What to expect

- Allow a few seconds for a switch. The app looks for two matching observations,
  checks the device list and default again before switching, then waits four
  seconds after a change. A receiver may need longer to report its link.
- Manually changing the default while the old device is still available pauses
  that direction. Choose **Check again** to resume, or wait until the highest
  available choice changes. The app can also see a change made by another program.
- An unavailable device is skipped. If the state of a higher-priority receiver
  is unknown, the app waits for verification. This can happen with two
  identical receivers, a missing reply or a stale reading.
- Apps pinned to a specific device may stay there. Automatic switching does
  not open a playback or recording stream. Active mixer, surround, microphone
  test and audio routing sessions can pause switching. If the operating
  system has no current default, set one in its sound settings first.
- **Refresh audio devices** checks saved receiver connections in that direction
  once, including when Automatic is off. Entering or leaving confirmed Gaming
  Mode starts a fresh scan for the new active rules. A failed link check remains
  unknown; it never authorizes switching to a receiver.
- If a device shows as unavailable after a driver change, check its name in
  system sound settings. Remove the old entry and add the current one.

## Use different devices in Gaming Mode

Enable the **Gaming Mode** card in **Settings > Audio**. Turn on the directions
you want to override and check devices from the corresponding normal list.
Their order follows that list. You can leave normal automatic switching off
and use just a gaming list.

The audio override follows the same foreground fullscreen detection as Smart
Polling, including borderless fullscreen on supported desktops. It does not
depend on keyboard Gaming Mode or require a connected keyboard. A maximized
framed window is not fullscreen on Windows. A fullscreen app in the foreground
activates the override. On Windows, use **Settings > Devices > Gaming Mode >
Restore on focus loss** to select the shared behavior. When off (the default),
the verified process keeps the override active even when you Alt+Tab, minimize
it, or switch to windowed mode. The override ends when all triggering processes
exit or are added to the shared exceptions. Switching to an excluded window
does not end another running game's session. When on, leaving fullscreen or
focusing an excluded app restores the normal mode. Smart Polling and automatic
keyboard Gaming Mode share this setting. For keyboard Linked Games activation,
the setting holds previously active links until their processes exit; explicit
While running links retain their timing. Linked profile switching and scoped
input playback keep their own rules. Linux and macOS retain their existing
foreground-based switching. This can include non-game apps. If fullscreen detection is unavailable, the
app waits rather than assuming a transition. The existing audio observation
and manual-override safeguards still apply.

**Restore previous settings** returns to the pre-game default only if that
device is available and the last switch made by the app still applies. A manual
switch, an unverified change or an unavailable original device can prevent
restoration. After a successful restore, the enabled normal **Audio devices**
priority lists resume automatically. If the original endpoint is unavailable,
the normal lists can choose an available device instead. Manual overrides and
unconfirmed writes still prevent automatic restoration. **Keep** holds the
confirmed gaming default even when another higher-priority device becomes
available. Audio devices shows **Keeping gaming device** until that endpoint
disconnects, becomes unavailable, or the OS default changes. The normal
priority list then resumes using fresh observations. **Check again** or a
new Gaming Mode session also releases the old hold. A new session starts
from the current system default and only holds a newly confirmed gaming
selection on exit. Playback and microphone are independent. Turning off the
override or exiting ends the session without restoring. Both the pre-game
default and the kept device are remembered only in memory.

## Exclude fullscreen apps from Gaming Mode, Smart Polling and automatic audio

Open **Settings > Devices > Gaming Mode** even if you have no keyboard
connected. Under **Fullscreen exceptions (all devices)**, enter one name
or absolute folder path per line, then choose **Save changes**.

| Platform | Application name to enter |
| --- | --- |
| Windows | Executable filename, such as `chrome.exe`. |
| Linux X11 | Window class, such as `firefox`. Check the second string of `WM_CLASS` with `xprop WM_CLASS`. |
| Linux Wayland | Executable filename, such as `firefox`. The compositor or focus helper must provide the app identity and fullscreen state. |
| macOS | Process name, such as `Safari`. Fullscreen detection needs Accessibility permission. |

Names match exactly and ignore case. Use `*` to match any number of characters
in a name, as in `steamwebhelper.exe*`. A folder includes every subfolder.
For example, `E:\Games\*` and `E:\Games` are equivalent, and `E:\*` covers
the drive. Use **Add folder** to browse for a directory. Blank lines
and duplicates are ignored. Correct any invalid lines and keep the list to
128 unique entries before saving.

The app checks the path of the running executable without scanning directories.
Windows drive paths ignore case. Linux and macOS paths are case-sensitive.
Folders saved for another platform stay in the list but have no effect there.
With a folder exception active, UnSynapsed needs the absolute executable path
to activate these automatic features. Some Wayland focus helpers omit it.

All profiles share the list on this computer. With Restore on focus loss off
on Windows, adding the triggering executable or its folder to the exceptions
ends its fullscreen session, even in the background. Focusing an unrelated
excluded app does not end an existing session. With the option on, the normal
foreground-based exception behavior applies. Manual Gaming Mode and explicit
Linked Games rules remain independent of fullscreen exceptions.

## Platform and receiver limits

| Platform | System defaults |
| --- | --- |
| Windows | Uses the Windows sound devices and preserves independently configured communications roles. |
| Linux | Uses local PulseAudio, PipeWire-Pulse or native PipeWire with WirePlumber. |
| macOS | Uses the CoreAudio input and output devices. |

An operating system can keep a wireless receiver available while the headset
is off. For supported Razer receivers, the app also checks a verified link
when it can identify a single matching connection. Ordinary USB, Bluetooth
and analog devices follow the OS availability report.

### Corsair HS80 MAX Wireless

On Windows, a selected HS80 MAX receiver in an enabled, active list can receive
read requests for its identity, headset presence and battery status. An explicit
refresh of its saved priority list also requests those reads. The check
requires USB `1B1C:0A97` and a single matching HID control interface in the
same physical device container. Simply opening Audio does not start this
check. It changes no headset settings and requires no Corsair application.

This check is experimental. A receiver can report a headset present without
responding to the battery request. An inconclusive reply stays unknown. Linux
and macOS skip the HID check and treat a recognized HS80 receiver as unknown.
If the OS does not expose the receiver's identity, a newly added device can
appear as an ordinary audio device. A previously recognized HS80 entry still
requires verification.

The implementation references the [Windows interface and live battery request](https://github.com/BrokeSkill/hs80-max-control)
and the [Bragi receiver protocol](https://github.com/ToastKiste21/corsair-hs80-max-re/blob/master/docs/bragi_protocol.md).
See the [protocol notices](hs80-protocol-notice.txt).
