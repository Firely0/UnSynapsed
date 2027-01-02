# Daily controls and sessions

Use [Devices & Modules](guide.md#device-support) to choose a specific connection. A receiver can expose different controls from a cable. Read the device first if the page offers **Read controls**. Close other controllers if a read fails or a setting changes back.

| What you want | How to do it |
| --- | --- |
| Prepare settings without touching hardware | Edit a local profile or choose **Save locally** where offered. |
| Change one live setting | Click the control, release the slider or save the assignment. Wait for confirmation before editing again. |
| Use a profile with the app closed | [Store a profile](guide.md#storing-profiles-on-the-device) on supported hardware. Confirm the destination slot and any new macro uploads. |
| Use a desktop effect, software remap or mixer | Start the relevant session and keep UnSynapsed running. Closing a window to the tray can leave a session active. |
| Compare saved and live values | Open the control’s **…** menu or the card’s **?** menu for grouped controls. **Load saved value** previews it. **Use device value** returns to the reading. **Save to profile** updates the local copy. |

## Mouse scrolling

Open **Customize > Scroll Wheel** on supported mice. Smart-Reel and Scroll
Acceleration have separate switches. On five-step wheels you can enter 1–5
in the number above the slider. Open the pairing utility to review compatible
receivers. Scanning and pairing each require a separate action.

## On-the-fly sensitivity (DPI 0)

Select a supported mouse and open
**Performance > On-the-fly Sensitivity**. Read controls for the current
connection, enable the feature and choose a DPI step. Use the
**DPI 0 · Live sensitivity** slider to adjust the current DPI without
creating an additional stored hardware stage.

For wheel adjustment, open **Customize**, select a mouse button, choose
**On-the-fly Sensitivity** from the action list and save the assignment.
If the mouse has no verified button mapping, open **App Shortcuts** and
assign an unused function key without modifiers (F13–F24 on Windows or Linux,
F13–F20 on macOS). Keep UnSynapsed running and hold the assigned button
or key while scrolling.

- **Windows** uses the selected mouse’s vertical wheel. When Windows can
  identify it as the only source, holding the shortcut stops normal scrolling.
  With other mouse inputs present, a temporary copy of UnSynapsed listens only
  for this mouse’s wheel steps. Apps still scroll. Releasing the shortcut or
  changing devices ends the adjustment. If a receiver combines wheel inputs,
  use the live slider or supported DPI up/down controls instead.
- **Linux** uses only the selected mouse’s vertical wheel. After saving the
  shortcut, select **Allow wheel input from this mouse for this session**.
  This requires an active, unlocked desktop with logind and
  [read access to that mouse](guide.md#linux-device-permissions). On Wayland,
  [check the selected input interface](guide.md#wayland-input-setup), then
  approve the function key in the desktop portal or
  [select a USB source](guide.md#wayland-shortcut-source). The wheel still
  scrolls in apps. If the receiver combines wheel inputs, use the live
  slider. Switching profiles or reconnecting requires fresh approval.
- **macOS** requires approval for each shortcut in the current session.
  Select **Allow any mouse wheel for this shortcut in this session** only
  if you want any mouse’s wheel to adjust the selected mouse’s DPI while
  you hold the shortcut. Continuous and horizontal scrolling pass through.

Releasing the shortcut or disabling the feature stops further adjustments.
The last DPI stays live until another DPI change, a profile or stage switch,
or the device itself replaces it. UnSynapsed does not write it to a saved
stage. Whether it survives a restart or reconnect depends on the device.

After restarting or reconnecting, read the assigned button again if
prompted. Use the same mouse and active profile. Independent X/Y settings
can prevent live adjustment.

## Advanced Shortcut Control (Beta)

On Windows, connect a BlackWidow V4 Pro 75% by USB or its receiver. Read the
active profile, open **Gaming Mode** and enable **Advanced Shortcut Control**.
This feature is off by default. Enable it separately for USB and the
receiver. UnSynapsed saves your choices automatically. Both connections share the profile’s shortcut
selections. Review them before starting.
The keyboard still controls the Gaming Mode indicator and Windows key.
Alt+Tab and Alt+F4 pass through unless you select them for blocking.

Review the warning before starting a session. If you selected shortcut
blocking, choose **Start on all keyboards**. Blocking affects every keyboard
on the computer. Otherwise, choose **Start**. The app changes the selected
keyboard’s device mode while Gaming Mode is active.

For automatic activation, choose **Start automatically for this profile** or
**Start automatically on all keyboards for this profile**. Review each profile
separately. UnSynapsed remembers the exact connection, profile, hardware slot
and shortcut choices on this computer. The permission can be used at launch
and when a manual or Linked Games profile switch returns to a reviewed profile.
Local input links that do not change the actual selected profile do not change
this permission. The previous session must finish restoring its original
device mode, and the active bank and Gaming Mode indicator must be verified
before starting another session. Unreviewed profiles stay inactive. If more
than one remembered keyboard is connected in the same workspace, start the
desired one explicitly rather than automatically choosing a hook owner.

Existing launch-only permissions still work at launch. To allow automatic
profile reentry, review the profile again with the new automatic button.
Exported profiles exclude these permissions.

The regular **Start** buttons apply to this session only. Stopping a
remembered control, editing its shortcut choices, or renaming or deleting
its profile clears that profile's permission without clearing other profiles.
A normal exit keeps the permissions; copied profiles do not inherit them.

Keep UnSynapsed running. During activation or a profile transition, wait for
**Loading…** to finish before changing Gaming Mode or shortcut choices. If
activation fails, review the reported error and use **Retry** when offered.
Close other controllers before retrying.

Choose **Stop Advanced Shortcut Control** before changing the receiver.
On stop or normal exit, UnSynapsed tries to restore the original mode only
for a session it started. Closing to the tray keeps the app running.
Reconnect the keyboard if the app stops unexpectedly.

## Polling rates

Look for **Polling Rate** under **Performance** or **Customize**. Available
rates depend on the device, connection and receiver firmware. The editor
shows the configured rate. To measure reports reaching Windows, see
[`--test-polling`](guide.md#diagnostics).

- **Desktop.** Choose a rate for regular use. UnSynapsed waits 300 ms after
  the last click before applying a live edit. Changing devices or profiles
  cancels a pending edit.
- **Full-screen.** Pick a different rate, enable **Smart Polling Rate
  Switcher** and review the confirmation. Selecting a rate alone saves a
  preference. Switching requires a verified live rate and at least two
  available speeds. Keep UnSynapsed running, including in the Windows tray.
- **While switching.** You can edit either rate on the active profile. For
  devices without a built-in Smart Polling option, UnSynapsed waits for
  two seconds of stable focus before changing rates. Some devices store
  ordinary polling changes. Supported high-speed overrides use a temporary
  setting. Choosing the same rate for both pauses switching for the rest
  of the session or until you pick two different rates.
- **On profile changes.** An approved rule can switch to the rate for the
  current foreground app as soon as the matching profile becomes active.
  Previewing or importing a profile never starts a rule.
- **On reconnect.** The confirmation tells you whether the rule is remembered
  on this computer. A saved rule resumes only after checking the device and
  profile. Session-only rules need to be enabled again.
- **To stop.** Turn off the switch or use **Stop switching** under
  **Devices & Modules**. Do this while the original profile is active so the
  desktop rate can be restored. A disconnection, slot change or error can
  leave the last rate on the device.

## Lighting and displays

On the original **Basilisk V3 Pro (30K)**, native Smart Dimming is
experimental. The owner [verified the setting](basilisk-v3-pro-smart-dimming.md)
over USB and Mouse Dock Pro but saw the lights dim only through the dock.
The stock receiver does not offer this native control. Software dimming
uses desktop pointer movement and requires UnSynapsed to keep running.

For RGB effects sent directly by compatible games, enable [game lighting](guide.md#game-lighting). To design your own scene, use the timeline.

1. Open **Chroma Studio**. Use **Design offline** to search for a device layout, or select a connected device.
2. Choose **New timeline** and **Add Effect**. Select the zones on the canvas. Drag the playhead to adjust timing and add colors. Reorder layers to change which effects appear on top.
3. Use **Play preview** to check the result. **Save** keeps the timeline locally. **Save as copy** preserves the original.
4. For hardware playback, choose the supported destination and start playback. Use **Stop** before handing lighting to another controller. You can also play a saved timeline from a compatible device’s **Lighting** page or [start it when UnSynapsed opens](guide.md#lighting-at-startup). Previewing a layout alone does not establish hardware support.

Use **Import** to [review a Synapse 3 or 4 `.ChromaEffects` export](guide.md#import-studio-lighting) or a local `.unsynapsed-lighting` backup. **Export** makes a local backup. [Wi-Fi lights and Hue](guide.md#add-wifi-device) use a separate local network connection.

Chroma Studio can play a saved key selection on another regional edition of the same model when both use the exact same LED map. If **Preview only** shows two different layouts, use **+ New** to select keys on the connected layout. If individual LED control could not be verified, close other lighting controllers and use **Check lighting again**. The original effect stays intact.

**OLED and emote displays.** Preview the image, banner, animation or emote in the editor before replacing a slot. For a live source, check the displayed device and readings before you apply it. End the preview when finished. A receiver with a built-in display needs its own connection, even when its headset is wired.

## Headsets and speakers

Open **Settings > Audio** for [system audio, app routing and virtual 7.1](system-audio.md). These controls work with ordinary headphones even if no Razer product is connected. The device pages below control individual products.

**System audio** shows the selected endpoint’s live volume and mute. The active page refreshes these values while you are idle. If your headset exposes Game and Chat separately, choose which one to change. You can restore a saved level explicitly.

On a Blade with speaker EQ, **Sound > Volume** adjusts a verified built-in speaker or headphone output. This requires Windows HD Audio or a Linux analog port with PulseAudio or PipeWire’s Pulse service and `pactl`. Check the name before editing. Switching jacks invalidates pending edits.

On Base Station V2 Chroma and Thunderbolt 4 Dock Chroma, open **Audio > Volume**. For Thunderbolt 5 Dock Chroma, open **Sound > Volume**. The system controls require an active USB playback endpoint that identifies itself as the same model. If the dock’s audio adapter reports a different ID, use your system mixer. Local edits leave the default volume alone.

For older USB headsets and microphones, see [USB audio connections](usb-audio.md) to find the right adapter, system mixer and microphone controls. The Seiren Emote uses `0524` for audio and `0F1B` for its display.

- **Barracuda V2 Pro** (0592 and 0593). During Synapse import, an explicit empty multi-function button list creates three **Disabled** draft settings, following Synapse’s restore behavior. Check **Single press**, **Double press** and **Long press** before applying them. An omitted list leaves all three untouched. An omitted press in a nonempty list stays unchanged.
- **Kraken BT** (0309, 0530 and 0534). Connect the headset in system settings and choose **Devices & Modules → Scan paired Bluetooth**. Open **Sound → Equalizer** or **Mic → Mic Equalizer** and choose **Read controls**. Device actions require an exact product match and successful reads of both EQs.
  - Selecting a preset or moving a slider edits your local profile. Apply a built-in preset with its headset button. To replace the ten Custom bands, choose **Recall Custom** first if another preset is active. Review **On device** and then choose **Write preview to device**. A modified built-in preset also uses Custom. Each step affects only the selected EQ.
  - **Restore headset EQ** steps back through verified changes on that side while the editor remains connected. Check the reported values again after reconnecting. Retention after power-off is unverified. UnSynapsed never reapplies these EQs automatically.
  - Use your system sound settings for Bluetooth volume and mute. Kitty V2 BT models (0562, 057E and 057F) also link to those settings and have no EQ cards.
- **Headset playback from Studio** (0309, 0530, 0534, 0562, 057E and 057F). The [manual color test](guide.md#headset-playback-from-studio) requires a recognized edition, an existing Bluetooth settings session and a lit Spectrum Cycling preset. Confirm both colors and the return to Spectrum Cycling before starting. Stop playback before changing Bluetooth settings. This beta keeps the saved brightness and sends no stored color edits.
- **Kraken V4 Pro.** Use the USB cable (`1532:0567`) to change settings while wired. To use the OLED hub (`1532:0568`), unplug the headset’s data cable, wake the headset and check the wireless link. On the cable or Bluetooth **OLED** page, select **OLED Control Hub** to open the connected hub. This leaves its current display settings intact. The hub can still respond to dial and display commands when the headset is offline. The battery reading comes from the headset.
  - Selecting a preset in **Sound** checks all ten bands and sends the curve if the old bands are still active. UnSynapsed keeps your Custom curve in the local profile. Linked Games switches presets without uploading bands. If only the name changes, select the preset in **Sound** to apply its curve.
  - Wait for **On device** before switching presets again. If an edit fails, UnSynapsed tries to read the controls back once. If the headset and the preview still differ, choose **Use device curve** to keep the headset’s settings or **Write preview to device** to apply the preview.
  - Under **Mic**, choose **Custom** to edit the ten bands on the headset. To check **Mic Enhancements** without a voice app, select **Start mic preview**, speak and switch **Vocal Clarity** on and off. Release the slider to hear a new level. Lower sidetone if you also hear your unprocessed voice. To send these effects to a call, stop the preview and set up [app audio](#app-audio-and-voice-calls).
  - Setting headset brightness to zero switches off its LEDs. Raising brightness switches them back on. The hub display has its own brightness setting.
  - For live colors, use the wireless link through the OLED hub, close other RGB apps and raise headset brightness above zero. In **Lighting**, select an effect such as **Static**, choose a color and click **Play effect**. Keep UnSynapsed open. **Stop live effect** restores the previous built-in effect if UnSynapsed still controls the lighting. The headset cannot report individual colors. With the USB cable, lighting controls are limited to brightness.
  - The **System Info** tile selects slides already on the hub. To show live CPU and memory usage, choose **Edit System Info**, then **Preview live readings**. Check the values, choose **Apply System Info** and review the slide replacement. Keep UnSynapsed running for updates. **Basic layout** uses CPU, memory and time without optional sensor services.
- **BlackShark V2 Pro (2023).** Connect the USB receiver (`1532:0555`) and wake the headset. Use **Custom** for a ten-band playback curve. The app recalls the edited preset and checks the saved bands. Mic EQ and software enhancements need a processed audio route to reach other apps.
- **BlackShark V3 Pro for Xbox.** Use the receiver in PC mode (`1532:0A55`) or connect the headset by USB (`1532:0A4E`). Bluetooth and Xbox console mode do not expose these PC controls. If you see **Ambiguous USB control interface**, connect just one headset or receiver of this model and refresh. To check the receiver, exit UnSynapsed from the tray and run `UnSynapsed --read-controls 0A55`. Use `0A4E` for the cable.
- **Leviathan V2 Pro and V2 X.** Select USB input and, on the Pro, **Soundbar** output. Read the device before editing. The Pro stores ten bands between −12 and +12 dB. The V2 X uses −10 to +10 dB in 2 dB steps and rounds odd gains down. The graph for a named preset is an approximation. Selecting **Custom** recalls the stored bands. A band edit or **Write preview to device** replaces them. Check **On device** for the confirmed values.
  - On reconnect, a saved preset selection keeps the soundbar’s current Custom bands. Only a confirmed change to the bands can restore a full curve. This also applies to Nommo V2 Pro. If an older profile cannot distinguish the two, UnSynapsed recalls the preset only.
- **Leviathan V2** (`0532` and `05A3`). Open **Local audio processing** beside the EQ. Choose your soundbar as the output and a different playback device as the source. Start local monitoring. The source stays audible. Check the device names above **Stop local monitoring** to confirm the route. The app applies the curve once to the monitored copy and leaves the saved soundbar preset alone. A linked game's preset can override the current curve while the game is running.
  - To hear what a non-flat curve adds, turn off any external EQ and switch between **With local EQ** and **Bypass local EQ**. The monitor matches both levels on a stereo reference by turning down the louder version. Perceived loudness varies with the recording. Center Focus and other effects stay active. Choose **End comparison** to return to the original level. Changing the profile, settings or active game can also end the comparison.
- **Nommo V2 Pro, V2 and V2 X.** Connect by USB to edit the ten-band EQ. The graph for a named preset is an approximation. On the Pro, you can select **Default** or recall **Custom** without resending the bands. On the V2, **Default** is a local preset. On the V2 X, selecting a built-in preset clears the hardware custom bands. Save your curve locally first. Linked Games uses the local audio monitor for EQ and leaves saved speaker settings alone.
  - On reconnect, UnSynapsed skips a V2 X preset switch that would clear non-flat Custom bands. Select the preset manually to make that change.
- **Nommo V2 Pro input source.** With the linked Wireless Control Pod in Audio mode, [press Source once](https://dl.razerzone.com/master-guides/RazerSynapse3/NOMMOV2PRO-00001370-en.pdf#page=19) to switch between PC and Bluetooth. Return to PC mode to edit settings over USB. The [reported USB response](https://github.com/remesis/UnSynapsed/issues/38) echoes the input query, so UnSynapsed cannot verify the current source and leaves switching to the Pod.
- **Nommo V2 Pro and V2 lighting.** Keep UnSynapsed running for live effects on the left and right speakers. Stop playback to return to the built-in animation. The speakers cannot report the colors you see. Close other RGB apps first, and reconnect USB if a color stays fixed.
- **Nari, Nari Essential, Nari Ultimate and BlackShark V2 Pro (0528)** use the receiver’s sidetone level. Off selects the minimum (−64). The upper limit is −20 on Nari and −18 on BlackShark. The slider shows the nearest supported percentage after a read. A voice app may need to be using the mic to hear sidetone. Adjusting this control does not open the microphone or change the default input.
- **Kraken V3 and V3 HyperSense** send sidetone level and enable together. Check the level before turning it on. If either value changes while you edit, refresh the controls before trying again.
- **Headset sidetone on Windows** can appear on Kraken Kitty V2 (`0560`), Kraken V4 X (`056D`), Kraken V4 X Sensa HD Haptics (`059F`) and Kraken Kitty V3 (`05B6`). Connect one headset and check the microphone and output names. Controls require the exact [adapter signal path](https://learn.microsoft.com/en-us/windows/win32/api/devicetopology/nf-devicetopology-idevicetopology-getsignalpath) and a dedicated [hardware monitor level](https://learn.microsoft.com/en-us/windows/win32/api/devicetopology/nn-devicetopology-iaudiovolumelevel). Some drivers hide those controls.
  - Each change shows the old and new settings. Choose **Confirm** to change only that monitor. **Enable** keeps the current level and requires an unmuted microphone. If the level is above −18 dB, use **Volume down** first. UnSynapsed caps increases at 3 dB per confirmation and −18 dB overall. These limits apply to the monitor signal. They cannot predict how loud the headset will sound.
  - **Disable** mutes the headset monitor and leaves its level in place. Changes can outlast the app. They never change the default device, unmute the microphone or replay from a profile. An active or ambiguous hardware path blocks local monitoring and **Mic Preview**. If Windows reports no separate path, switch off any external monitoring before trying local sidetone.
- **Local sidetone** is available on Kraken Kitty Edition, Kraken Ultimate, USB Sound Card, Kraken Kitty V2 Pro, Kraken Kitty V2, Kraken V4 X, Kraken V4 X Sensa HD Haptics and Kraken Kitty V3. Use headphones and turn off any separate monitoring first. Choose the headset microphone and its matching output. Set a low level and click **Start local sidetone**. The card shows both endpoints while active. The monitor plays the dry signal in the headset only. The slider reaches at most 15% of the input amplitude. Actual delay depends on your audio devices.
  - Choose **Stop local sidetone** or set the slider to zero to close the mic. Leaving the device, hiding the app, switching profiles, disconnecting or sustained loud input also stops capture. Reopening a profile never grants permission to start again. This monitor and Mic Preview cannot run together.
- **Sampling Rate** under **Mic** targets the selected USB capture endpoint. Seiren V3 Pro and Seiren V3 Chroma 32-Bit DSP list 48 and 96 kHz. The Mini, original V3 Chroma and V2 Pro also list 44.1 kHz. The V2 X lists 44.1 and 48 kHz.
  - Windows and macOS enable only the rates reported by that endpoint. Stop any active [capture sessions](https://learn.microsoft.com/en-us/windows/win32/api/audiopolicy/nf-audiopolicy-iaudiosessionmanager2-getsessionenumerator) and close apps with [exclusive access](https://developer.apple.com/documentation/coreaudio/kaudiodevicepropertyhogmode). Confirm the change and wait for readback. Choose your previous rate and confirm again to switch back. An imported preference never restarts the device.
  - On Linux, the server controls the hardware rate. UnSynapsed leaves the shared audio clock unchanged.
- **Mic test** works on the Seiren V3 Mini, V3 Chroma, V3 Pro and V3 Chroma 32-Bit DSP.
  1. Check the selected USB input and rate under **Mic**. Stop any active mixer or monitoring route first. On Linux, choose the test stream rate here. PulseAudio or PipeWire may resample the source. This setting applies only to the test.
  2. Click **Record 5 seconds** and speak normally. Use **Discard** to stop early. The app captures at most five seconds of the selected input in memory. No audio file is created.
  3. Check **Peak** and RMS in dBFS. A peak close to 0 dBFS can indicate clipping. Try reducing mic gain, or move closer for a quiet signal. Review gain under **EQ → Microphone** on the two DSP models. The test leaves hardware and system levels alone.
  4. Click **Refresh playback devices**, choose your headphones, then click **Play sample**. Playback uses up to 15% of the recorded amplitude. Use **Clear sample** before recording again.
  5. Switching apps, leaving **Mic**, selecting another profile, disconnecting or hiding the window discards the sample. The test expires after two minutes even if left open. Reconnecting never resumes it.
- **Tap detection** on the Seiren V3 [Mini](https://apps.razer.com/synapse/products/1386/mw/rzHardwareEventsProtocol25Parser.263d10d7b781aad6a8fc.js), [Chroma](https://apps.razer.com/synapse/products/1391/mw/rzHardwareEventsProtocol25Parser.02cdb59648d8a6fe265c.js), [Pro](https://apps.razer.com/synapse/products/1422/mw/rzHardwareEventsProtocol25Parser.2767406ce038a857ff72.js) and [Chroma 32-Bit DSP](https://apps.razer.com/synapse/products/1446/mw/rzHardwareEventsProtocol25Parser.d827c18d8725bbbadd19.js) depends on receiving [gesture events](https://apps.razer.com/synapse/products/1386/mw/6259.a794c27892daea48af5e.js). The app checks the private HID collection on interface 2 for the Mini or 3 for the other models. It accepts only report `05`, event `43` (hex). Firmware can handle gestures entirely on the device. A mute or volume change alone never counts as a tap.
  1. With the mic connected, open **Stream Mixer → Tap shortcuts** and select **Check taps**. This reads the button only. Keep the mixer stopped if you just want to test the button.
  2. Try single, double and triple presses and a hold. The counter beside each gesture shows what reached the app. The usual device actions still run, so check mute before going live.
  3. Start a reviewed Stream Mixer session. Next to a detected gesture, choose **Volume up**, **Volume down** or **Mute**, then select a fader. Each press changes the level by 10 points or mutes it. You can target either master or a connected input such as **Microphone**. Muted and zero-level faders need a manual adjustment before they can play again.
  4. **Both** adjusts the input in both mixes. Unlink its levels to adjust **Stream Mix** or **Playback Mix** separately. Mutes stay independent even with linked levels. With **Monitor Stream Mix** enabled, playback follows the stream inputs and keeps its own master level.
  5. Changing routes, links or monitoring clears assignments. Choose **Stop** in the shortcut card or leave the tab to stop detection. Switching apps, profiles, presets or devices also ends the shortcuts. Level changes stay in the preset. The mixer has its own **Stop mixer** button.

  These shortcuts only control the app mixer. The [Mini editor](https://apps.razer.com/synapse/products/1386/ui/static/js/6055.cf6a1355.chunk.js) lets you assign double and triple taps in Synapse. Its single tap stays fixed. The app shortcuts leave the USB mic, system volume and factory bindings alone. The separate **Mute Button** mode on the two V3 Chroma models controls the hardware.
- **Seiren V2 Pro and V2 X** use a **Local peak limiter**. The Pro also has a **Local high-pass filter (80 Hz)**. The [Pro service interface](https://apps.razer.com/synapse/products/1346/mw/AudioCamyT1.affd6f1650d83da1920f.js) and [X service interface](https://apps.razer.com/synapse/products/1347/mw/AudioCamyT2.83014f613dc37b3a9c28.js) depend on Razer software for analog controls. UnSynapsed maps imported switches to its own digital filters. The limiter holds peaks to 80% of full scale and cannot repair audio clipped before USB capture. Lower the input gain if that happens.
  - Select the USB mic and plug headphones into its monitor jack. Choose **Start mic preview** to listen for up to a minute. The preview stops on sustained loud input and plays at up to 15% of the processed amplitude. If you also hear a dry signal from the hardware monitor, lower it before comparing.
  - To record the processed signal, choose **Start app mic** and select the virtual input shown on the [app microphone route](#app-audio-and-voice-calls) in your recorder. **Bypass local filters** lets you compare without losing your settings. Recording the USB mic directly or using **Stream Mixer** always bypasses these filters. Opening a profile never opens the mic.
- **Mic Preview** routes a connected microphone to your chosen headphones for up to a minute. Choose **Start mic preview** and speak. Select **Stop mic preview** or leave the Mic page to finish. Local preview effects apply to what you hear in this session.
- **Voice Gate** on Kraken Tournament Edition 2019 (0520) and Kraken Kitty V2 Pro (0554) uses a 0–100 threshold. Zero is the lowest enabled threshold. Turn the gate off to bypass it. Older five-step UnSynapsed levels keep their previous strength, so an old 3 appears as 60. Import the original Synapse file again to recover a level that an earlier import dropped.
- **Sound, EQ and Enhancement** depend on the device. An input source chooses what to listen to. An output selector routes sound to speakers or a headset. Changing a system default affects other apps and requires separate approval.
- **Surround** can use a second playback endpoint. Choose the front output, check channel assignment with **Test speakers** and **Test alignment**, then start playback. Stop the mixer before testing other audio routes.
- **Demo** lets you hear a local spatial mix with an individual speaker or the full layout. Open **Calibration** to reposition a supported speaker. This local renderer uses [MIT KEMAR measurements](https://sound.media.mit.edu/resources/KEMAR.html) by Bill Gardner and Keith Martin. It does not install THX or a virtual audio driver.

### Title EQ for linked games

On devices with **Sound > Game Profiles**, link a game or program first. Open **Title EQ**, select the link and enter a name. Edit the **Immersive** and **Competitive** curves independently. Each starts flat. **Save and use** stores both curves for that title and product and selects the displayed mode. Change the selection under **Audio Output** to compare the two curves, return to a preset or use your normal settings. Removing the output link removes its curve pair.

Start **Local audio processing** or the [app playback route](#app-audio-and-voice-calls) yourself. Check the source, output and linked curve shown on the card. The latest active link with an audio choice controls this monitored copy. Opening a game cannot start monitoring. A local title curve replaces the local EQ in that mix and leaves the product’s own EQ alone.

On **Clio**, **Clio X** and **Soma Pro**, use **Surround > Speaker Mode > Game Profiles**. Choose **Surround** and **Start surround**. With an independent source, both processed speaker pairs use the title EQ and retain their separate three-band adjustments, levels and delay. When the front speakers supply the source, only the rear pair gets the curve. Alignment clicks and speaker tests keep their normal settings.

The two **Title EQ** entries use the same stereo reference. UnSynapsed estimates energy across the EQ bands and, where available, the headphone renderer, then reduces the louder setting. The comparison uses equal energy per octave at 48 kHz. Your track, normalization and hardware can change the result. Speaker routes apply stereo EQ. Blade speaker adjustments start at 250 Hz. The three lower bands apply to headphones. The regular **Immersive** and **Competitive** entries use generic local tuning. No licensed title packs are included.

Use **Export** under **Import / Export · JSON** to fill the text box, then **Copy**. To reuse the pair, paste the text into another link’s box and choose **Import**. Review the draft before saving or choose **Discard**. The `UnSynapsed.TitleEQ/1` format carries a name and two lists of ten whole-number gains, from −12 to +12 dB in the order displayed. It omits device names, app paths, routes and playback permissions.

### App audio and voice calls

On supported USB and receiver connections, choose **Mic processing for apps** to share your processed microphone with voice apps or **Audio processing for apps** to hear playback effects. Stop the preview or mixer first. Saving or importing a profile never starts a route.

On a Blade with speaker and headphone EQ, open the equalizer and choose **Standard** for the built-in speakers or **Headphones** for the analog jack. **Audio processing for apps** checks that the selected port is active. Choose the virtual output in your player to hear one processed stream. If you plug in headphones or change output presets, check the port and restart the route. **Start local monitoring** is a separate option that leaves a second source audible.

**Windows and macOS** can use one already installed stereo virtual cable. Select **Find installed cables** and choose the pair. Windows checks for the standard [VB-CABLE](https://vb-audio.com/Cable/) device. macOS checks for [BlackHole 2ch](https://github.com/ExistentialAudio/BlackHole). UnSynapsed does not install drivers or change system defaults for this route. Use one direction at a time and keep the cable separate from other audio, including system and communications outputs.

| What you want | In UnSynapsed | In your game or voice app |
| --- | --- | --- |
| Mic EQ and effects | Under **Mic**, select the USB microphone. Check who can listen to the cable and choose **Start app mic**. | Select the cable’s recording endpoint as input. With VB-CABLE, this is normally **CABLE Output**. |
| Playback effects | Under **Sound** or **Enhancement**, choose a USB playback device and select **Start app audio**. | Select the cable’s playback endpoint as output. With VB-CABLE, this is normally **CABLE Input**. |

The adapter needs exactly one active playback endpoint and one active recording endpoint. An extra Line Out on the same adapter can prevent selection, even if that output uses a different channel layout.

Anyone listening to the selected cable can receive the mic. During an app mic session, playback cycling skips that cable and UnSynapsed blocks shortcut and stand switches to it. On Windows, **Save app output** also blocks new assignments to the active mic cable. Check existing app assignments before starting a call. Other apps sending sound to that cable can still be heard on the call. Stop processing before using the cable for anything else.

### Linux audio for other apps

On supported headsets, you can send playback or microphone audio through UnSynapsed without changing your system defaults. Use PipeWire with `pipewire-pulse` and `pw-cat`. Stop any preview or mixer first.

| What you want | In UnSynapsed | In your game or voice app |
| --- | --- | --- |
| Playback effects | Choose the headset output under **Sound** or **Enhancement** and click **Start app audio** | Select **UnSynapsed Audio** as the output |
| Mic EQ and effects | Choose the USB microphone under **Mic** and click **Start app mic** | Select **UnSynapsed Mic** as the input |

You can run both at once. For stereo playback on headsets with spatial processing, turn off **Spatial Audio** under **Demo**. Apps using the physical headset directly hear only its hardware settings.

If **Start app mic** times out, check that `pipewire` and `pipewire-pulse` are running in the same desktop session and that `/usr/bin/pw-cat --help` works. UnSynapsed selects raw audio automatically on both older and newer versions of `pw-cat`. Choose the connected USB microphone again, start processing and wait for **UnSynapsed Mic** to appear in your voice app.

### Check or stop app audio on any platform

The active card shows the selected endpoints, local effects and signal level. **Flat** means no local effects are active. Hardware EQ can still run on the device. While speaking or playing audio, choose **Check app routing** for a snapshot of apps the OS identifies on the virtual endpoint. The list stays in memory for eight seconds. Windows reports active, individually identifiable audio sessions. macOS needs Core Audio process information. Linux checks direct active links with `pw-dump`. Some clients can be hidden or routed indirectly. A moving meter alone cannot confirm which microphone a call uses.

If a route fails to start, close any app holding the endpoint exclusively, confirm that both ends are available and select the devices again. A lost connection or changed microphone selection stops the route. Reconnecting requires another **Start**. A profile change or quitting UnSynapsed also stops processing.

Closing the window to the tray stops the microphone by default. To keep a call going, explicitly enable **Keep this mic active in the tray** after starting the app mic. Choose **Stop app mic** from the tray to stop capture immediately. This permission ends with the session.

## Stream Controller profiles

The Stream Controller (`0D06`) and Stream Controller X (`0D09`) can use an optional Windows connection to [Loupedeck](https://loupedeck.com/blog/important-update-razer-device-support-restored/). UnSynapsed leaves automatic profile switching to Loupedeck. **Stream Mixer** presets control audio independently.

1. Connect one controller of this model and open its profile in Loupedeck. In UnSynapsed choose **Home → Loupedeck Profiles → Check Loupedeck**. This reads profiles, the current choice and the app switching setting. The list expires after a minute and stays out of saved profiles.
2. For automatic switching, use [Adapt to App](https://support.loupedeck.com/dynamic-mode-on/off.html) in Loupedeck. Older versions call it **Dynamic Mode**. While it is on, UnSynapsed shows the current profile only. Click **Check Loupedeck** for a fresh reading.
3. For manual switching, turn **Adapt to App** off in Loupedeck and check again. Select a profile, click **Review**, check both names, then click **Use profile**. This can change the actions on the controller. UnSynapsed checks the list and device again before sending one request and reads the active profile back over a fresh connection. If unconfirmed, check Loupedeck before trying again. Select the previous profile the same way to return.
4. For firmware or brightness, close Loupedeck first and read the controller again. These controls need exclusive serial access. They work independently of the optional companion.

No app is installed or launched. On request the bridge looks for Loupedeck2 or Logi Plugin Service under Program Files in your Windows session. It accepts one [process-owned IPv4 loopback listener](https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getextendedtcptable) and verifies the connection owner before the WebSocket handshake. It cannot use ambiguous ports, duplicate controllers or incompatible profile responses. A check can fail even with the software installed. Use Loupedeck directly in that case.

The [controller](https://apps.razer.com/synapse/products/3334/mw/rzDeviceChelsea.aa78d816159a2ebaca55.js) and [controller X](https://apps.razer.com/synapse/products/3337/mw/rzDeviceChelsea.40adef0271dd60c37826.js) providers define the local requests. Their [profile](https://apps.razer.com/synapse/products/3334/mw/183.d3148d8cccf118d171d9.js) and [follow mode](https://apps.razer.com/synapse/products/3337/mw/183.0de891d05f9e02bdf723.js) handlers describe the response fields. This integration has been tested against simulated responses.

## Mixers

For a supported **Stream Mixer**, use **Add input**, choose the source and select distinct playback and stream outputs. **Link levels** moves both gains together. **Monitor Stream Mix** lets you hear the stream mix. Review the source and destination names with **Start mixer**. Choose **Start audio** to open the streams.

The **Audio Mixer** has a separate routing grid. Choose from Mic, Chat, Music, Game, Optical, Line In and System. Enable each input in the desired mix. The **Mic Equalizer** card links to this grid. After you start the desktop mixer it lists the live destinations for Mic. Check the input, routing, mute and master levels if a mix is missing. **Mic Monitor** affects Playback Mix only. The curve stays on the desktop.

Under **Mic → Mic Setup**, choose **Read mic and 48 V status** for one [USB status report](https://apps.razer.com/synapse/products/1342/mw/AudioMixer.09596e0a5fb86545775d.js) from the selected Audio Mixer. This works with the mixer stopped and opens no recording stream. It shows the Mic In jack and the phantom power flag separately. The result expires after ten seconds. Read it again after any change. An unavailable reading leaves power unknown. When **Follow physical faders and buttons** is active, the controls already supply status.

**Mic level · local mix** adjusts the desktop mix. Physical input selection, preamp gain and 48 V switching stay on your equipment. The [mixer provider](https://apps.razer.com/synapse/products/1342/mw/5736.a8418df3f0b9b49057e5.js) handles input selection and preamp gain separately from software levels. A connected jack alone cannot identify which input is selected. UnSynapsed leaves gain and phantom power out of profile imports and automatic restore.

| Destination | Use |
| --- | --- |
| Playback Mix | What you listen to |
| Stream Mix | A separate output for the audience |
| Line Out | A selected physical or virtual output |
| Voice Chat | What you send to chat. The Chat input is excluded to prevent a return loop. |

Use **Follow physical faders and buttons** to follow changes from the desk. The first report establishes the starting positions. Local microphone and line-in processing applies to the running mix. It leaves the source available to other apps with their own settings.

Open **Live routes** while mixing to see each active input, its unmuted buses and their destinations. **Check app routing** requests a snapshot of the apps playing to that channel. The list clears after eight seconds. On Linux the mixer check reads the local PulseAudio or PipeWire Pulse service through `pactl`. Hidden sessions and indirect connections may be absent.

To change a device during a session, choose **Refresh devices**, then **Change audio devices**. Select the replacements and choose **Review routing**. Review every input, including muted microphones, before you choose **Start audio**. The old streams close before the new ones open, so expect a short interruption. The mixer keeps the levels, mutes, links, monitor setting and routing grid. Cancel before confirming to keep the current devices.

If a device disconnects, refresh and check each **Unavailable** channel or output. The page can show the previous device name while you stay on it. Identical names never authorize a replacement. Starting again requires your approval. Check for a playback output feeding itself, a return through a virtual cable or another active audio session. Chat cannot feed Voice Chat. A saved preset does not start capture.

## Cooling, cameras and monitors

- **Laptop Cooling Pad.** A target change confirms the speed the pad was asked to use. The pad does not report measured fan speed. Check for a real change in airflow.
- **Blade speaker and headphone EQ.** On Blades with both output presets, **Standard** starts at 250 Hz. **Headphones** also includes 31, 63 and 125 Hz. Older UnSynapsed profiles keep flat bass for previously saved seven-band curves. Reimport your original Synapse profile to recover missing gains, or use **Restore preset** for the factory values.
- **Blade laptops.** Connect the recommended adapter. In Performance mode, compare the target and allowed range with the measured RPM. The app can cancel a change if the power source changes or the adapter supplies too little power.
- **Fans.** Read the controller. Select the port and check its reported speed. Choose a mode and, for a custom curve, a supported temperature source. Review each port using **Review fan settings** or use **Review connected fans** for a group. For a temporary program, use **Stop fan session** and check that the previous settings return. Confirm restoration before relying on automatic control.
- **Cameras.** Read available settings before choosing a preset. If a manual control is disabled, check the corresponding automatic mode and the camera’s reported range. Framing and HDR choices vary by connection.
- **Preview source.** On Windows and Linux, select the connected camera by its dashboard name and number. Changing sources stops the previous preview and opens the selected camera’s own controls. Choose **Enable Preview** to start video, then choose a format. Video stays in memory. Preview never records video or captures microphone audio. After unplugging or changing cameras, start preview again. The app never falls back to another camera.
- **Camo Studio.** Backgrounds and filters are optional effects in a separate app. Stop the preview before using another camera app. Camo offers a lifetime Pro license with the [Kiyo V2](https://camo.com/razer-kiyo) and [Kiyo V2 Pro](https://camo.com/razer-kiyo-v2-pro). Check your license with Camo for the Kiyo V2 X. The link in **Camo Studio** opens a public information page in your browser. UnSynapsed never activates a license or starts a virtual camera.
- **Focus.** The Focus editor contains both automatic and manual focus, including on the original Kiyo models. Existing profiles keep both choices.
- **Camera defaults.** Use **Review camera profile reset** to see the saved controls, preferences, views, view shortcuts and reconnect settings for the selected camera profile. **Remove listed items** clears those local entries across this model’s connections. It leaves other profiles and the camera untouched. The desktop permissions are removed first. If saving the profile fails, review the remaining entries before trying again.
- **Driver defaults.** On Windows or Linux, read the camera and select **Read driver defaults**. Each tab lists verified manual values reported by the [Windows camera driver](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ks/ns-ks-ksproperty_item) or [Linux V4L2](https://docs.kernel.org/userspace-api/media/v4l/vidioc-queryctrl.html). **Preview** stages one changed value beside its control. Choose **Revert** or **Write preview to device**. Automatic modes, framing and manufacturer extensions are excluded. No factory reset is offered.
- **Kiyo V2 Pro (0E0A).** Under **Camera → Exposure**, **Auto exposure limit** is the bright-light setting called **Shutter Guard** in Synapse. Enable automatic exposure and read the camera again. The switch requires a readable firmware version and a valid response from this camera. It stays out of automatic profile restore. Manual exposure still follows the range reported by the driver. The physical privacy cover works independently. The app cannot tell whether the lens is covered.
- **Camera view shortcuts.** On Windows or Linux, save a view in **Camera → Pan & Tilt** on 0E08, 0E0A, 0E0B or 0E0C. Assign a key beside one of the five saved presets or in **Global Shortcuts**. The key sets zoom, pan and tilt on the selected USB connection while that profile is active. The camera checks its current limits on each press. Assign the key again after editing the saved position, renaming the profile or moving to another connection. A shortcut never starts video or moves the view at startup.
- **Displays.** Choose the intended panel, resolution and refresh rate. Check the new mode before selecting **Keep**. Choose **Revert** or allow the confirmation to expire if the mode is unusable. Check color profiles separately.

See [device compatibility](catalog-audit.md) for transport limits and the [macro guide](guide.md#editing-and-recording-macros) for triggers, play modes and uploads.
