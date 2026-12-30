# USB controller identification

The [controller test](guide.md#test-a-usb-controller) uses the operating system's current input state. A matching USB ID alone identifies a possible device. The driver must expose one matching controller for a reading to appear. Button numbers and axes are local to the driver. They cannot identify physical assignment addresses or onboard slots.

## Check the controller connection

Open **Overview** for the polling rates available on the selected connection. Xbox, PlayStation and Bluetooth identities open directly in Overview. Your existing PC assignments stay in the local profile. USB console IDs can still offer the driver input test. Raiju Bluetooth IDs only identify the model.

| PC connection | Polling rates in Hz | SOCD choices |
| --- | --- | --- |
| Original Wolverine V3 for Xbox, USB cable | 250, 1000 | — |
| Wolverine V3 8K PC, cable or Pro receiver | 250, 1000, 2000, 4000, 8000 | — |
| Wolverine V4, cable or Pro receiver | 250, 500, 1000, 2000, 4000, 8000 | Neutral, First, Last |
| Raiju V3 Pro and Signature Edition, cable | 250, 500, 1000, 2000 | Neutral, First, Last, None |
| Raiju V3 Pro and Signature Edition, receiver | 250, 500 | Neutral, First, Last, None |
| Kitsune, USB | 250, 1000 | Neutral, First, Last, Absolute Up, None |

SOCD controls how simultaneous opposite directions resolve. **None** disables cleaning. Kitsune also offers instant switching and strip brightness. Its PC interface has no assignment editor.

The five dedicated receiver IDs show battery level. Connect by cable to calibrate or set a sleep timer. On the original Wolverine V3 Pro, cable and receiver share an ID. Calibration and polling require a successful cable check.

## Test while adjusting a controller

Open a supported PC connection and select **Start test** on the tab you’re editing. The meters show what your operating system receives. A local draft can differ from the active settings.

- **Customize** shows the D-pad beside its direction settings or SOCD controls. A diagonal highlights two directions. Opposite inputs stay visible if the driver reports them separately.
- **Triggers** shows left and right pressure from 0% to 100% beside the mode controls. The Wolverine V3 Tournament Edition 8K PC has no Triggers settings.
- **Thumbsticks** shows each stick beside the deadzone controls. Right and up are positive. Under **Sensitivity Clutch**, select **Assign a control…**, choose the clutch action and a button, then review the assignment in Customize before saving. This shortcut leaves the controller untouched until you save or apply the draft.

Windows uses [Gamepad readings](https://learn.microsoft.com/windows/uwp/gaming/gamepad-and-vibration) or [ArcadeStick directions](https://learn.microsoft.com/uwp/api/windows.gaming.input.arcadestickbuttons) only when converting back identifies the [same raw controller](https://learn.microsoft.com/uwp/api/windows.gaming.input.rawgamecontroller.nonroamableid). Linux recognizes [named D-pad buttons](https://docs.kernel.org/input/gamepad.html) and the [xpad driver’s axis layout](https://github.com/torvalds/linux/blob/master/drivers/input/joystick/xpad.c). A generic HID axis number alone cannot establish a label.

For numbered controls on any platform, choose **Identify controls…** when offered. Release everything, move just the indicated control, hold it briefly and let it return to rest. Follow each prompt. Check the live preview, then confirm the labels for this test. Combined trigger axes and ambiguous motions keep the numbered readout. **Reset** clears your labels without calibrating the controller.

Select **Stop test** to finish. Changing tabs or profiles, losing focus, removing the controller or opening the assignment editor clears the test and its labels. No test runs at startup. These paths have been checked with simulated inputs and still need physical verification.

## Return a Wolverine V3 to Xbox mode

Connect the controller directly by USB. On the original [Wolverine V3 Tournament Edition for Xbox](https://www.razer.com/console-controllers/razer-wolverine-v3-tournament-edition) and [Wolverine V3 Pro for Xbox](https://www.razer.com/console-controllers/razer-wolverine-v3-pro), press **Function + Menu + X** for Xbox mode. Press **Function + Menu + A** for PC Tournament mode to edit settings again. These shortcuts work on the controller itself. The V3 8K PC and V4 models have different controls.

You can also unplug the receiver, leave only the wired controller connected, read its controls and select **Customize → Switch to Xbox mode…**. The app checks the cable, active preset and polling rate again after confirmation. On the Pro, USB ID `0A4C` alone cannot distinguish the receiver from the cable.

Expect a brief disconnect. UnSynapsed sends the command once and checks for the Xbox USB identity twice on the same port within ten seconds. The Tournament Edition changes from `0A45` to `0A43` and the Pro from `0A4C` to `0A3F`. An unavailable or changed port leaves the result unconfirmed. Check the controller before retrying. The Xbox interface offers no PC settings. A profile change or reconnect never sends this command.

## Save Wolverine V3 Pro lighting

On the original Xbox V3 Pro in PC mode (`0A4C`), open **Lighting → Read controller lighting**. Both the cable and receiver need a valid active slot and a response from the same controller. The app checks the PC LED mode without changing it.

Edit **Brightness** or **Effects** in the local profile. At the top of the page, compare the on-device reading with the saved value, choose **Apply saved** and confirm the slot. Each action changes one setting. UnSynapsed reads the controller again to verify the result. The review expires after 90 seconds. A local profile change or reconnect never applies this lighting automatically.

- Brightness requires a single RGB logo or backlight region. The five settings are 0%, 25%, 50%, 75% and 100%.
- Off and Spectrum Cycling use the active profile. Static also requires a readable palette. If the controller cannot return it while another effect is active, Static stays unavailable.
- Static reuses matching colors and appends new ones after the eight built-in colors. If all eight custom entries are in use, choose one to replace and check its color before confirming.

The controller profile and color reports have been tested with simulated responses. Physical verification is still needed.

## Test Wolverine V3 Pro audio pulses

On Windows and Linux, connect only the original V3 Pro (`0A4C`) by USB in PC Tournament mode. Unplug its receiver, close games that use vibration, then read the controller settings. All four motors must already have nonzero levels. Adjust each motor under **Haptic Intensity** if needed.

Start playback on your default output. Under **Customize → Audio-reactive pulses**, choose 5%, 10% or 15% intensity and select **Start audio pulses**. The app monitors the output locally for up to 30 seconds. It uses no microphone and saves no audio. A rise in bass can trigger a 65 ms vibration with at least 650 ms between requests. Continuous sound may produce no pulses.

Select **Stop audio pulses** at any time. Switching apps, leaving Customize, starting receiver pairing or changing the controller, profile, motor gains or default output also ends the test. The app can skip a beat while it verifies the connection. A stalled interface loses permission. The test never changes motor levels or starts on reconnect.

The driver must expose adjustable, timed feedback on the same controller. Windows uses [duration-limited haptic feedback](https://learn.microsoft.com/uwp/api/windows.devices.haptics.simplehapticscontroller.sendhapticfeedbackforduration) on the [matched controller](https://learn.microsoft.com/uwp/api/windows.gaming.input.rawgamecontroller.simplehapticscontrollers). Linux uses [one temporary FF_RUMBLE effect](https://docs.kernel.org/input/ff.html) and needs write access to that gamepad’s event node. A working input test alone cannot establish vibration support. If UnSynapsed cannot match the output or limit the pulse, the preview is unavailable.

The pulses follow the audio level. They carry no directional game events. The timing and cancellation paths have been tested with simulated output and still need physical verification.

## Connections without a settings editor

These hexadecimal product IDs use vendor ID `1532`. The evidence covers device identity and connection type. The input test has been checked with simulated readings. Individual controllers still need physical verification.

| Product IDs | Models | Identification evidence |
| --- | --- | --- |
| 0300 | Hydra | [SDL controller database](https://github.com/libsdl-org/SDL/blob/main/src/joystick/SDL_gamepad_db.h#L263), [Hydra guide](https://dl.razerzone.com/master-guides/Hydra/HydraOMG-ENG.pdf#page=3) |
| 0401, 0402 | Panthera in PS4 and PS3 modes | [SDL mode IDs](https://github.com/libsdl-org/SDL/blob/main/src/joystick/SDL_gamepad_db.h#L264-L265), [Panthera guide](https://dl.razerzone.com/master-guides/Panthera/Panthera-OMG-EN.pdf#page=7) |
| 0705 | Raiju Mobile over USB | [Raiju Mobile guide](https://dl.razerzone.com/master-guides/RaijuMobile/Razer%20Raiju%20Mobile%20Online%20Master%20Guide%20-%20ENG.pdf), [SDL USB entry](https://github.com/libsdl-org/SDL/blob/main/src/joystick/SDL_gamepad_db.h#L457), [transport IDs](https://www.pcgamingwiki.com/wiki/Controller%3ARazer_Raiju_Mobile) |
| 0900 | Serval over USB | [Serval guide](https://dl.razerzone.com/master-guides/Serval/ServalOMG-ENG.pdf#page=11), [SDL USB and Bluetooth entries](https://github.com/libsdl-org/SDL/blob/main/src/joystick/SDL_gamepad_db.h#L724-L725). The two transports share this ID. |
| 0A00, 0A03, 0A14, 0A15 | Atrox for Xbox One, Wildcat, Wolverine Ultimate, Wolverine Tournament Edition | [SDL Xbox One controller list](https://github.com/libsdl-org/SDL/blob/main/src/joystick/controller_list.h#L447-L450) |
| 0A29 | Wolverine V2 | [Linux xpad device table](https://github.com/torvalds/linux/blob/master/drivers/input/joystick/xpad.c#L281) |
| 0A2E | Wolverine V2 Chroma | [Community USB descriptor report](https://steamcommunity.com/groups/SteamClientBeta/discussions/0/5946473955227611618/), [PCGamingWiki](https://www.pcgamingwiki.com/wiki/Controller%3ARazer_Wolverine_V2) |
| 1000, 1004, 1007, 1008, 1100 | Raiju, Raiju Ultimate, Raiju Tournament Edition, Panthera Evo, Raion Fightpad | [SDL PlayStation controller list](https://github.com/libsdl-org/SDL/blob/main/src/joystick/controller_list.h#L154-L160). The Bluetooth IDs 1009 and 100A are excluded. |
| 100B, 100C | Wolverine V2 Pro in PS5 mode, cable and receiver | [SDL wired and wireless IDs](https://github.com/libsdl-org/SDL/blob/4994654d4f2d5c96a0faa972ebbb6c653f939d56/src/joystick/usb_ids.h#L106-L107) |
| 1010, 1011 | Wolverine V2 Pro in PC mode, cable and receiver | [SDL alternate mode IDs](https://github.com/libsdl-org/SDL/blob/4994654d4f2d5c96a0faa972ebbb6c653f939d56/src/joystick/usb_ids.h#L108-L109), [Wolverine V2 Pro mode switches](https://dl.razerzone.com/master-guides/WolverineV2Pro/RazerWolverineV2Pro-en.pdf#page=4) |

The Wolverine V2 Pro has separate switches for PS5 or PC mode and for wired or wireless use. The two PC IDs are **identification only**. They have no input test or settings editor in UnSynapsed.

## How a controller is selected

- **Windows** requires one matching physical unit and one [RawGameController](https://learn.microsoft.com/en-us/windows/uwp/gaming/raw-game-controller). The test checks the application-specific [NonRoamableId](https://learn.microsoft.com/en-us/uwp/api/windows.gaming.input.rawgamecontroller.nonroamableid) again before each reading. It never guesses an XInput slot.
- **Linux** checks the USB parent, input node, vendor and product, then requires a separate [gamepad or joystick](https://docs.kernel.org/input/gamepad.html) button collection. It reads current button states and absolute axes with [evdev queries](https://github.com/torvalds/linux/blob/master/include/uapi/linux/input.h#L161) and leaves the controller available to other applications.
- **macOS** requires existing Input Monitoring permission and one USB joystick or gamepad collection under the selected device. Shared access uses [IOHIDDeviceGetValue](https://github.com/apple-oss-distributions/IOKitUser/blob/main/hid.subproj/IOHIDDevice.h#L495-L512) only for absolute input elements. Output and feature reports are excluded.
