# Daily controls and sessions

Use [Devices & Modules](guide.md#device-support) to choose a specific connection. A receiver can expose different controls from a cable. Read the device first if the page offers **Read controls**. Close other controllers if a read fails or a setting changes back.

| What you want | How to do it |
| --- | --- |
| Prepare settings without touching hardware | Edit a local profile or choose **Save locally** where offered. |
| Change one live setting | Click the control, release the slider or save the assignment. Wait for confirmation before editing again. |
| Use a profile with the app closed | [Store a profile](guide.md#storing-profiles-on-the-device) on supported hardware. Confirm the destination slot and any new macro uploads. |
| Use a desktop effect, software remap or mixer | Start the relevant session and keep UnSynapsed running. Closing a window to the tray can leave a session active. |
| Compare saved and live values | Use the control’s **…** menu where available. **Load saved value** previews it. **Use device value** returns to the reading. **Save to profile** updates the local copy. |

## Mouse scrolling

On supported mice, open **Customize → Scroll Wheel**. Smart-Reel and Scroll
Acceleration have separate switches. Where the hardware offers five speed
steps, the slider shows LOW, MEDIUM and HIGH; the numeric badge still accepts
1–5. The existing profile menus remain available for saved and live values.
The HyperSpeed pairing card opens the existing receiver utility for supported
wheel-equipped mice. Opening it does not scan or pair a device.

## Mouse performance

Use **Performance → Sensitivity** to edit the current DPI or supported stages.
The per-control profile menu still compares saved and live settings. Polling
rate choices follow the current USB or receiver connection. For the smart
polling switcher, select a different full-screen rate, enable the switch and
review the confirmation; the switch reflects the active session rather than
an unconfirmed request. The software switcher is also available on any catalog connection with a
registered, verified polling control offering at least two rates, even when
its original software has no switcher. Keyboards and controllers use the
same Polling Rate card (Customize or Performance, depending on the model).
Profile-only fallback readings without a verified active rate do not arm a
rule. The single confirmation includes the software compatibility notice
only for software switching.

Keep UnSynapsed running (the Windows tray is sufficient). The rule is
session-only; choosing the full-screen rate saves that preference to the
selected local profile, but does not automatically start switching. Desktop
and full-screen rates remain editable while switching is active. Rapid rate
clicks are combined for 300 ms before a verified live operation; only the
last selection is sent. A changed connection or profile invalidates pending
edits without discarding saved preferences. Software-based switching waits for two seconds of stable full-screen or
desktop focus to avoid repeated writes and uses the normal verified rate
change. Native switching keeps its original behavior, including the
temporary high-speed selector where supported. Stop switching before disconnecting, switching
profiles or exiting so the desktop rate can be restored. An unexpected
disconnect, external edit or crash may prevent restoration.

## Lighting and displays

For RGB effects sent directly by compatible games, enable [game lighting](guide.md#game-lighting). To design your own scene, use the timeline.

1. Open **Gamer Room**. Use **Design offline** to search for a device layout, or select a connected device.
2. Choose **New timeline** and **Add Effect**. Select the zones on the canvas. Drag the playhead to adjust timing and add colors. Reorder layers to change which effects appear on top.
3. Use **Play preview** to check the result. **Save** keeps the timeline locally. **Save as copy** preserves the original.
4. For hardware playback, choose the supported destination and start playback. Use **Stop** before handing lighting to another controller. A saved scene or offline layout alone does not establish hardware support.

Use **Import** to review a supported `.ChromaEffects` file or a local `.unsynapsed-lighting` backup. **Export** makes a local backup. [Wi-Fi lights and Hue](guide.md#add-wifi-device) use a separate local network connection.

**OLED and emote displays.** Preview the image, banner, animation or emote in the editor before replacing a slot. For a live source, check the displayed device and readings before you apply it. End the preview when finished. A receiver with a built-in display needs its own connection, even when its headset is wired.

## Headsets and speakers

- **BlackShark V2 Pro (2023).** Connect the USB receiver (`1532:0555`) and wake the headset. Use **Custom** for a ten-band playback curve. The app recalls the edited preset and checks the saved bands. Mic EQ and software enhancements need a processed audio route to reach other apps.
- **Nommo V2 Pro, V2 and V2 X.** Connect by USB to edit the ten-band EQ. The graph for a named preset is an approximation. On the Pro you can recall **Custom** without resending the bands. On the V2 X, selecting a built-in preset clears the hardware custom bands. Save your curve locally first. Linked Games uses the local audio monitor for EQ and leaves saved speaker settings alone.
- **Nommo V2 Pro and V2 lighting.** Keep UnSynapsed running for live effects on the left and right speakers. Stop playback to return to the built-in animation. The speakers cannot report the colors you see. Close other RGB apps first, and reconnect USB if a color stays fixed.
- **Mic Preview** routes a connected microphone to your chosen headphones for up to a minute. Choose **Start mic preview** and speak. Select **Stop mic preview** or leave the Mic page to finish. Local preview effects apply to what you hear in this session.
- **Sound, EQ and Enhancement** depend on the device. An input source chooses what to listen to. An output selector routes sound to speakers or a headset. Changing a system default affects other apps and requires separate approval.
- **Surround** can use a second playback endpoint. Choose the front output, check channel assignment with **Test speakers** and **Test alignment**, then start playback. Stop the mixer before testing other audio routes.
- **Demo** lets you hear a local spatial mix with an individual speaker or the full layout. Open **Calibration** to reposition a supported speaker. This local renderer uses [MIT KEMAR measurements](https://sound.media.mit.edu/resources/KEMAR.html) by Bill Gardner and Keith Martin. It does not install THX or a virtual audio driver.

### Linux audio for other apps

On supported headsets, you can send playback or microphone audio through UnSynapsed without changing your system defaults. Use PipeWire with `pipewire-pulse` and `pw-cat`. Stop any preview or mixer first.

| What you want | In UnSynapsed | In your game or voice app |
| --- | --- | --- |
| Playback effects | Choose the headset output under **Sound** or **Enhancement** and click **Start app audio** | Select **UnSynapsed Audio** as the output |
| Mic EQ and effects | Choose the USB microphone under **Mic** and click **Start app mic** | Select **UnSynapsed Mic** as the input |

You can run both at once. For stereo playback on headsets with spatial processing, turn off **Spatial Audio** under **Demo**. Apps using the physical headset directly hear only its hardware settings.

The temporary routes stop when you stop processing, change the device profile, disconnect the device or quit UnSynapsed. Closing the window to the tray also stops the microphone. Loading a profile never starts recording.

## Mixers

For a supported **Stream Mixer**, use **Add input**, choose the source and select distinct playback and stream outputs. **Link levels** moves both gains together. **Monitor Stream Mix** lets you hear the stream mix. Review the source and destination names with **Start mixer**. Choose **Start audio** to open the streams.

The **Audio Mixer** has a separate routing grid. Choose from Mic, Chat, Music, Game, Optical, Line In and System. Enable each input in the desired mix.

| Destination | Use |
| --- | --- |
| Playback Mix | What you listen to |
| Stream Mix | A separate output for the audience |
| Line Out | A selected physical or virtual output |
| Voice Chat | What you send to chat. The Chat input is excluded to prevent a return loop. |

Use **Follow physical faders and buttons** to follow changes from the desk. The first report establishes the starting positions. Local microphone and line-in processing applies to the running mix. It leaves the source available to other apps with their own settings.

Use **Stop mixer** before changing endpoints. If a route is rejected, check for a missing source, an output used as its own input or another active audio session. A saved preset does not start capture.

## Cooling, cameras and monitors

- **Laptop Cooling Pad.** A target change confirms the speed the pad was asked to use. The pad does not report measured fan speed. Check for a real change in airflow.
- **Blade laptops.** Connect the recommended adapter. In Performance mode, compare the target and allowed range with the measured RPM. The app can cancel a change if the power source changes or the adapter supplies too little power.
- **Fans.** Read the controller. Select the port and check its reported speed. Choose a mode and, for a custom curve, a supported temperature source. Review each port using **Review fan settings** or use **Review connected fans** for a group. For a temporary program, use **Stop fan session** and check that the previous settings return. Confirm restoration before relying on automatic control.
- **Cameras.** Read available settings before choosing a preset. If a manual control is disabled, check the corresponding automatic mode and the camera’s reported range. Framing and HDR choices vary by connection.
- **Displays.** Choose the intended panel, resolution and refresh rate. Check the new mode before selecting **Keep**. Choose **Revert** or allow the confirmation to expire if the mode is unusable. Check color profiles separately.

See [device compatibility](catalog-audit.md) for transport limits and the [macro guide](guide.md#editing-and-recording-macros) for triggers, play modes and uploads.

Existing Smart Polling devices retain their original switcher behavior. The expanded software-only support is opt-in and displays a compatibility notice; the foreground debounce applies only to the expanded support. Software switching uses the same verified polling control and connection-specific Hz limits as a manual rate change. For onboard profiles it checks the slot identity and receiver before and after a change without querying device mode. Native switching keeps its original mode checks.
