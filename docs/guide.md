# UnSynapsed guide

[Back to the README](../README.md)

- **Setup** · [Build and permissions](#building) · [First launch](#first-launch) · [System tray](#opening-the-app-and-using-the-tray)
- **Devices** · [Support](#device-support) · [Pairing](#pairing-a-mouse-or-keyboard) · [Wi-Fi](#add-wifi-device) · [Catalog controls](#editing-a-catalog-device) · [Dedicated controls](#dedicated-mouse-and-dock-controls)
- **Profiles and macros** · [Linked Games](#linked-games) · [Synapse 2 migration](#migrating-from-synapse-2) · [Synapse 3 migration](#migrating-from-synapse-3) · [Synapse 4 profiles](#moving-device-profiles-from-synapse-4) · [Import macros](#importing-macros) · [Record and edit](#editing-and-recording-macros) · [Recovery](#importing-and-recovering-local-data)
- **App** · [Privacy and storage](#privacy-and-files) · [Verify a download](#verify-a-download) · [Firmware](#device-firmware) · [Updates](#manual-updates) · [Diagnostics](#diagnostics)
- **Development** · [Testing and limitations](#validation-and-limits) · [Contributing](../CONTRIBUTING.md) · [Translations](../locales/README.md) · [References](#references)

## Device support

Click **×** on a tab, or middle-click it to close it. The dashboard stays first and always open. Closing a tab keeps the device connected. Select **+** after the last tab to reopen a closed one. Drag a tab to move it. The app remembers the closed tabs and the order. Under **Settings > Devices > Device controls**, reopen the last available closed tab, restore all closed tabs or reset the tab order. Older settings files record which tabs were closed without their order. You can also reopen a device or module from the dashboard.

To return to your last tab, enable **Settings > General > Reopen the last tab on startup**. This waits for the selected device and remembers your Studio page. Returning to Ambient leaves screen capture off.

Choose **Arrange** on the dashboard. Drag cards within Devices or Modules. With keyboard navigation enabled, press **Tab** to focus a card and use the arrow keys to move it. Choose **Done** or press **Esc** to open cards again. Click either section heading to collapse it. Order and collapsed sections are saved locally as you go. Disconnected devices keep their places when they return, and the columns adjust to the window. **Arrange > Reset** restores both sections and their original order. These choices leave the tabs, active editor and hardware alone.

Right-click a supported receiver card or its routed device for pairing details. **Open Pairing Utility** selects the receiver for review. For a numbered unit, select its own card first.

Open **UnSynapsed > Devices & Modules**. Select a row in **Connected hardware** or search the **Device catalog** by product or connection ID. Choose **Open device page** or, for a dedicated editor, **Open device editor**. On supported connections, **Read controls** sits beside **Open device page** even when **Additional controls** is collapsed.

**Connected** filters by the latest hardware scan. A verified mouse connected through a supported dock appears alongside the dock. **Via dock** identifies the receiver. **With controls** filters by registered hardware support. The **Overview** tab lists controls for the selected connection. Settings marked local only stay on this computer.

When you connect two copies of the same model, look for **(1)** and **(2)** on the dashboard and device tabs. Choose the numbered device before editing profiles, changing lighting or assigning buttons. Return to the dashboard to access the main library. For Bluetooth devices, use **Scan paired Bluetooth** first. [Multiple Raptor monitors on Linux](#multiple-raptor-monitors-on-linux) have a separate selection procedure.

The number identifies a connection in the current session. UnSynapsed groups the interfaces on one USB device and separates matching product IDs when it can identify their physical connections. A cable and a receiver can be alternate routes to one device. If the operating system cannot distinguish two endpoints, unplug the other device before making changes. Some devices depend on their USB port for identity, so check your profile after moving a cable or swapping identical devices.

USB presence is checked about every 2 seconds. A full inventory refresh runs about every 20 seconds or when the list changes. For the active dedicated mouse, battery checks run about every 5 seconds. Dock contact is checked about once per second and a change prompts a fresh charging read. **Rescan USB** requests an immediate update. For the Wireless Control Pod, use **Read controls** to refresh the level manually.

The [catalog](../devices/catalog.tsv) lists **667 connection IDs**. One product can have several IDs for different connections, functions or editions. The December 2026 Synapse dashboard accounts for 336 models. The catalog also includes older products, separate USB functions and display inputs. Four shared or generic IDs do not identify a unique model. Product 02A8 has no confirmed name or layout. See [device compatibility](catalog-audit.md) for the breakdown.

For older hardware, check [local assignments](legacy-usb.md), [USB audio](usb-audio.md), [controller tests](controller-input.md) or [case lighting](case-lighting.md). **Identification only** means you can look up the ID but the app cannot change its settings.

In **Device catalog**, search for a setting in English or your current app language. For example, both **Sensitivity Matcher** and **Empfindlichkeit abgleichen** work in German. Select a result to see the matching section and card. Open the device page to jump there. If you have two copies, pick the numbered one you want. The page can read device settings as usual. Search and navigation do not apply changes. Some controls depend on the connection or a successful read.

For a Raptor 27, search for the display ID to identify the video input. Use the main entry for controls. Choose **0F12** for RZR1400–RZR1402 or **0F28** for RZR1405–RZR1407 (165 Hz). The USB stand handles lighting separately.

After **Read controls**, **OS display** shows the Windows display name or Linux connector. **Video connection** identifies the HDMI, DisplayPort or USB-C input from the panel. DDC/CI status shows whether the monitor answered picture requests. **USB lighting stand** reports the independent USB connection. If two video inputs match, leave one active and read again. USB lighting can still work when picture controls are unavailable.

| Coverage | What works |
| --- | --- |
| 335 products | Model-specific navigation in the [layout registry](../devices/layouts.json). The built-in product images cover the same products. |
| 213 products | 11,096 logical inputs across keyboards, mice and other devices. Of these, 10,104 have positions in the layout registry. Keys use one default layout per model. Fixed inputs stay disabled. |
| 332 products | The [settings registry](../devices/panels.json) describes 5,764 fields on 980 of 1,120 tabs outside Help. The other tabs contain information, input layouts or controls that depend on live data. |
| 335 dashboard products on Windows and Linux | 332 have a setting write or pairing command. Three have separate actions for audio modes, fan sessions or a microphone display. Of 489 unambiguous connections, 445 have a hardware path. Check your specific connection, firmware and platform. |
| 116 products | [Onboard profiles](#storing-profiles-on-the-device) on supported connections. 81 support multiple slots and 35 have one. Onboard macro storage is a separate capability on 76 models. |
| 50 products | [Local playback](#local-playback) can replace selected controls while the app runs. Save starts playback after the device and output checks pass. |
| Wireless pairing | The [pairing utility](../crates/engine/src/pairing.rs) checks four receiver accessories and compatible original mouse and keyboard dongles. |
| 7 Wi-Fi lights | [Local discovery and lighting](../crates/wifi/src/wifi/mod.rs) for Key Light Chroma and six Aether models. |
| 66 catalog mouse models | Add and remove sensitivity stages on 96 wired or receiver connections. The editor also checks the range, step and independent X/Y support for each sensor. |
| 45 catalog mouse models | Selected physical switches can be queried on compatible routes. Each write depends on successful DPI, switch inventory, layer and assignment reads on the connected device. |
| Naga V2 Pro | Wired and receiver battery status, model-specific power and sensitivity, mapping, tracking distances, wheel stages and two live lighting zones. The hardware paths are experimental. |
| Naga V3 Pro and Mouse Dock V2 Pro | Dedicated editors share the paired connection. See the hardware checks below. |

### Pairing a mouse or keyboard

1. Close Synapse. Connect only the receiver you want to use. Disconnect the new device’s charging cable and original dongle. Turn off other devices of the same model.
2. Open **Pairing → Open Pairing Utility** on the dock page, or select the receiver under **Devices & Modules**. Select **Check receiver**. A sleeping device still occupies its slot.
3. Choose **Scan for mouse** or **Scan for keyboard**. Set the device to 2.4 GHz and press a button or key near the receiver. Bluetooth pairing in Windows is separate.
4. Check the model in the scan results, then select **Pair device**. Wait for verification before reconnecting other receivers.

| Receiver | Compatible mice | Compatible keyboards |
| --- | ---: | ---: |
| Mouse Dock V2 Pro | 17 | 9 |
| Mouse Dock Pro | 11 | — |
| HyperPolling Wireless Dongle | 17 | 3 |
| HyperFlux V2 Hard Edition | 19 | 9 |

The HyperPolling Wireless Dongle (`00B3`) pairs with **one device at a time**. Choose **Check receiver** to see which firmware is installed. Keyboard firmware supports the BlackWidow V4 Tenkeyless HyperSpeed and both sizes of the BlackWidow V4 Low-profile HyperSpeed at up to 4,000 Hz. To change the dongle between mouse and keyboard firmware, follow [Razer’s instructions](https://www.razer.com/newsroom/product-news/4000-hz-hyperpolling-expands-blackwidow). UnSynapsed checks both chips and leaves firmware updates to Razer.

**Using a bundled dongle** · Open **Customize > HyperSpeed Multi-Device Pairing** on the original mouse or keyboard. The selector also lists original receivers connected over USB. Choose **Check receiver**. The original device keeps its slot. You can add one compatible device of the other kind. For example, a Viper V2 Pro and BlackWidow V3 Pro can share a receiver. Pro Click Mini and Pro Type Ultra use a separate pairing list.

The choice of dongle matters. For example, when pairing a Naga V2 HyperSpeed and a BlackWidow V3 Pro, use the mouse dongle. A [Joro](https://www.razer.com/eu-en/gaming-keyboards/razer-joro) can join a compatible mouse dongle. If a device appears in Razer’s compatibility list only under an old or Bluetooth ID, UnSynapsed needs a matching radio ID before it can offer pairing.

In **Customize**, the pairing card shows the other device when the receiver confirms the pair. Select a connected device’s name to open its settings. For **Joro**, connect the compatible mouse receiver and choose **Open Pairing Utility > Check receiver > Scan for keyboard**. For **Reclusa Mini 65%**, use the keyboard receiver and scan for a mouse. If more than one receiver could hold the pair, check the selection before you scan.

The [compatibility table](../crates/engine/src/pairing/original.rs) includes 400 candidate combinations across 35 original receivers. Each receiver has its own list of supported guests, so swapping dongles can change compatibility. UnSynapsed also checks the primary device and the receiver’s two-slot report. Hardware combinations are experimental. If the check fails, check for a firmware update for the specific model. A mouse that can pair with a dock may still come with a single-device dongle. See [Razer’s pairing guide](https://mysupport.razer.com/app/answers/detail/a_id/6188).

Paired-device cards and the pairing utility show the same bundled model photos as the dashboard, including sleeping devices. If a photo is unavailable, a generic device icon is shown.

If the slot you need is occupied, **Unpair…** asks you to confirm removal. Have a spare input device or cable ready. **Stop waiting** cannot undo a command already sent. Check the receiver again after an interruption. The controls available through a receiver can differ from those available over USB.

The Mouse Dock V2 Pro and HyperFlux V2 can each host a compatible mouse and keyboard together. If they’re already paired, wake both and choose **Check receiver**. You can leave both pairings in place.

**One mouse at two computers** · A receiver’s device slots do not tell you how many receivers a mouse remembers. If you already have two receivers, test each one alone with the mouse in 2.4 GHz mode before pairing anything. A new pairing may replace the old one. UnSynapsed cannot add receiver memory to the mouse.

For example, the standard DeathAdder V3 Pro receiver (`00B7`) and the [Smooth Touch edition’s bundled HyperPolling receiver](https://mysupport.razer.com/app/answers/detail/a_id/20273) (`00C3`) are different. Razer specifies that the Smooth Touch edition pairs only with its supplied receiver. The utility can add a compatible keyboard to `00B7`. It does not replace the original mouse on either receiver.

**Compatible receivers** on a model’s **Overview** page lists pairing options even when the device is offline. Once the app verifies a connection, it shows the radio ID and the receiver carrying it. For example, a Naga V2 Pro can use radio 00A8 through the original [Mouse Dock Pro](https://www.razer.com/gaming-mice-accessories/razer-mouse-dock-pro) (USB 00A4).

On the original dock, open **Customize → Check connection**. This reads saved pairings. Charging the mouse alone doesn’t pair it.

- **No paired devices** means the dock reported an empty list. Unplug the Naga’s cable and original dongle, take it off the dock and switch to 2.4 GHz. If the pointer already moves through the dock, leave the pairing alone and check the receiver again. Otherwise, choose **Scan for mouse** and press a mouse button near the dock. Choose **Pair device** only if you recognize the scan result.
- If the dock lists your Naga, it’s already paired. Disconnect any other connection for that model, such as the cable (00A7) or original receiver (00A8). Wake the mouse in 2.4 GHz mode and choose **Rescan USB**.
- If the list is unreadable or the pairing is unknown, choose **Check receiver** again before changing anything.

Adding or removing a device on a Mouse Dock V2 Pro changes the available polling rates. After confirmation, UnSynapsed tries to return temporary lighting and polling to their previous values on the affected awake devices. If it can't verify the change, check the receiver and the active profile before trying again. Restart any previews you still want to use.

On these pairing receivers, a confirmed sleep and wake or a USB replug can restore a device’s saved settings. Changing the other slot, missing a receiver reply or resolving a duplicate connection won’t reapply the same profile.

With no selected dock profile, the Mouse Dock V2 Pro card shows **Connected** when the dock is on USB and **On dock** during a Naga V3 Pro dock session. A selected profile still shows its name.

To change the stored lighting on a **Mouse Dock V2 Pro** with a Basilisk or another supported mouse, open the dock’s **Lighting** tab and choose **Refresh**. Adjust brightness or choose **Static**, **Breathing**, **Dual breathing**, **Spectrum Cycling** or **Wave**, then select **Apply**. This saves the change to the dock only. If the pairing or lighting changed during editing, refresh and check both settings before trying again.

The dock can also use the first [Chroma Link game color](game-lighting.md) without an active mouse editor. Game lighting checks the base separately and leaves the stored dock scene and mouse profiles unchanged.

When a Naga V3 Pro is paired, wake it and use its dock connection. That session also supports live effects and automatic switch-off rules. A sleeping Naga still owns its paired slot.

For **high polling rates**, open the paired mouse’s **Performance** tab. Available rates depend on the mouse, receiver, firmware and whether a keyboard shares the receiver. Some receivers have a live rate and a separate rate for each stored slot. The editor distinguishes the two when the device reports both. The selected rate is a setting. To measure how many motion reports actually reach Windows, see [Diagnostics](#diagnostics).

When a keyboard shares a **Mouse Dock V2 Pro** (`00F1`), the following mice can offer **2,000 Hz** after a successful live polling read and a mouse firmware check. A sleeping keyboard still counts. If either check fails or only a stored rate is available, the limit stays at 1,000 Hz. Wake the mouse and choose **Refresh** to check again.

| Mouse | Minimum mouse firmware |
|---|---|
| Basilisk V3 Pro, Basilisk V3 Pro 35K, Basilisk V3 Pro 35K Phantom Green Edition, Cobra HyperSpeed | 3.0.1 |
| Cobra Pro | 3.0.2 |
| Basilisk V3 Pro 35K Xbox 25 Anniversary Edition | 1.0.5 |
| Basilisk V4 Pro | 1.0.12 |
| Basilisk V4 HyperSpeed | 1.0.16 |
| Naga V3 Pro | 1.2.0 |

When a Naga V3 Pro shares a Mouse Dock V2 Pro with a keyboard, the receiver may reject high-speed reads. If the pairing and profile stay the same and the mouse confirms a standard rate, **Performance** shows that rate as **Read only**. Polling changes, Smart Polling and the battery cap are unavailable on this connection. You can still edit local profiles. Refresh the device after changing the pairing.

On the Mouse Dock V2 Pro, both readings can show 8,000 Hz after reconnect while Windows receives about 1,000 reports per second. When the active linked slot, receiver and power policy all agree on 8,000 Hz and the mouse is paired alone, UnSynapsed can briefly switch the live rate to 1,000 Hz and back. This leaves the saved slot rate intact. Reselecting 8,000 Hz also requests a check. A routine refresh only reads the rates.

**Low Power Mode** sets the battery percentage at which the mouse starts saving power. On mice with a 5–100% slider, select a live rate of 1,000 Hz or less before adjusting it. UnSynapsed saves the setting to the selected local profile and checks the device after a live change. Synapse can keep its own cached value. Close it before testing and use **Refresh** in UnSynapsed to check the mouse. Sleep time and low-battery lighting are separate settings.

If the keyboard wheel scrolls, close Synapse and open **Customize → Volume wheel**. **Restore volume** clears both local Standard wheel overrides for that profile. If **Check keyboard mode** shows the keyboard is in software mode, review the active slot before choosing **Activate standalone**. For custom wheel playback, connect the keyboard directly or use its own receiver. A shared receiver can report both wheels as the same input.

### Receiver indicators

Connect the original USB receiver and open **Lighting > Receiver indicators**. On the DeathAdder V4 Pro, its Carbon Fiber Edition and the Viper V4 Pro, choose what the left, middle and right indicators show. Each can display battery level, connection quality, polling rate or DPI, or stay off. Viper V4 HyperSpeed uses the same editor when its receiver confirms all three settings.

Connection quality updates with device scans while the receiver is open. The scale runs from 1/4 (red) to 4/4 (green). An unavailable reading does not change the indicator settings. When a dock or another receiver carries the mouse connection, the original receiver’s settings stay with that receiver.

### Add WiFi Device

Use **Dashboard > Add WiFi Device** or **Devices & Modules > Wi-Fi lights**. Open the dialog explicitly and select **Search** to browse the local lighting service for five seconds. **Add by IP** accepts a numeric, directly connected private or link-local IPv4 address. A search result alone never saves a device. Select **Verify and add** to check the product number and hardware address. **Identify**, **Read settings** and **Apply** reconnect and check the identity again. After a DHCP address change, add the light again to update its address. **Forget locally** removes the saved record without resetting the light.

Give a saved light a private **Name on this computer** and select **Save locally**. Clear the field and save to return to the product name. A label follows the verified device across address changes. The picker retains the individual suffix and shows the address if two labels and suffixes match.

For a name visible to other devices, stop any override and select **Read network name**. This separate action checks the light’s reported mDNS name. Enter a new name, confirm network visibility, then select **Change network name**. The app checks the original name, identity and ownership before sending it. It reads the name back to verify the change. If the light disconnects, read its name again before retrying. Renaming the light leaves your private label and Wi-Fi network settings unchanged.

- For a new **Key Light Chroma**, join the light's setup Wi-Fi from your operating system. Select **Set up Key Light → Identify Key Light** and check that your light flashes. Its setup protocol sends the home Wi-Fi name and password in clear text on that network. Only continue on the isolated network you trust. After setup, rejoin the home network and select **Search**. UnSynapsed never stores the password in its configuration or runs a shell command with it.
- For **Aether Lamp Pro, Lamp, Light Bulb, Light Strip, Monitor Light Bar and Standing Light Bars**, complete initial Matter commissioning separately. Use **Find lights** once the light has joined your network. UnSynapsed does not implement Matter commissioning or cloud accounts.
- Controls depend on device replies. They include white and RGB brightness, white panel temperature, power in normal device mode and advertised static, breathing and spectrum effects. Light bars check their supply limits. Key Light Chroma requires the white panel at 15% or below before enabling Chroma. Each write requests a fresh reading for verification.
- **UnSynapsed override** requires an active, unlocked desktop. Linux requires a local logind session. Windows and macOS require a live sleep listener. Lock, loss of the desktop or sleep ends the override when reported. Stopping while the app is still reading the light cancels the pending edit. A command already sent may have reached the light. The app checks the identity and current owner before attempting to return the light to normal mode. Start a new override after unlocking or waking. Power transitions can interrupt delivery, so check the light if the app cannot verify the return.
- On the **Aether Monitor Light Bar**, idle and display-off rules can turn the light off temporarily during override. Windows also offers **When Windows shuts down or restarts**. This separate choice is off by default and requires a confirmed shutdown or restart while the app still owns this bar. Ordinary exit, lock, sign-out and sleep never request this shutdown action. It can run only while Windows still allows the app and network to operate.
- **Aether Lamp**, **Lamp Pro** and **Light Bulb** show a white or Chroma selector when the lamp reports one of those two modes. A combined mode does not offer a switch. If a light without a verified selector reports white only, or its mode cannot be confirmed, the lighting controls and new overrides stay unavailable. Check the light and its controller, then use **Read settings**.
- The **Aether Light Bulb** editor uses 3,000–7,000 K. A reading outside this range stays visible. Temperature editing is unavailable until the light reports a supported value. UnSynapsed never changes the temperature to fit the slider.
- A saved Key Light must report that it is free before identification or an edit. UnSynapsed rechecks the light’s identity and owner immediately before changing a setting. If the light reports an owner or cannot confirm that it is free, release control in the other app and select **Read settings**. UnSynapsed never claims or releases Key Light ownership.
- To adjust several saved Key Lights, select one of them and enable **Link Key Lights for one change**. Include up to ten more lights. Adjust one brightness level, temperature or advertised effect. Review each proposed change by name, then choose **Apply linked changes**. Each light is checked again. A busy, changed or unsupported light is skipped. Check the result for each light and use **Read settings** before editing again. Successful changes stay in place if another light fails. The selection is temporary.
- When Key Light Chroma or Aether Lamp Pro offers **Wave**, you can select it and adjust **Wave Rate**. The direct preset has no verified rotation selector. A speed change retains the direction reported by the light. **Wheel** is a separate effect.
- For software playback, select the Aether light and choose **Open live effects**. Turn on **UnSynapsed override**, select an effect and choose **Start streaming**. **Wave** travels around the Lamp Pro’s columns or up and down its rows. The strip and monitor light bar offer left, right, inward and outward. Bends preserve LED order on the strip. Standing Light Bars offer up and down. These are app-rendered directions based on the model layouts. Changing the direct preset cannot store these extra directions.
- The same four lights support **Tidal** with two colors. [**Audio Meter**](#audio-meter) uses local playback levels where available, including on Lamp and Light Bulb. Adjust **Effect brightness** for this stream. Use **Stop effect** to return to a readable quick effect, or turn off override to return control to the light.
- **Ambient** on an Aether device page can share a display region with up to 32 selected Aether lights. Turn on override, color lighting and brightness on each light. Turn off Chroma Link on those lights. Check the names and local addresses, select the lights and choose a display, region and rate (2–25 fps). **Map colors to LEDs** fits the same region to each light’s own shape, including bends and gaps. **One color** sends the region’s average. **Start Ambient** replaces the selected live effects and sends color samples over the local network. Use this only on a trusted network. Nothing in a saved scene, shortcut or layout can start sharing.
- **Stop Ambient** is available on an Aether page, in **Find lights** and under **Chroma Studio > Ambient**. Stopping one member ends the entire screen group and releases the selected overrides. A failed screen read, lost ownership, changed strip length, a monitor bar’s active sleep rule or desktop lock also ends the group. Unlocking does not restart it. Closing to the tray leaves it running. On Wayland the same display and [sharing rules](#ambient-on-wayland) apply to all active Ambient effects.
- On an **Aether Light Strip**, open **Device layout** to compare configured and detected LEDs. Studio and Chroma Link leave any LEDs after the last configured section dark. Select a bend count to divide the full strip into sections again. If you remove an extension and the layout no longer fits, playback uses one straight section. A length change detected during playback ends the override.

For a saved Studio effect with both global and device-specific layers, choose **Review** under **Advanced Effects**. Check which layers will play, then choose **Play global layers**. This works with the selected Aether light under override and with a selected Hue Entertainment area. Device and zone selections, key input, battery effects, screen capture and unavailable audio stay out of the stream. The saved effect stays unchanged.

Choose the same saved Studio effect on more than one light or area to share its clock. A light joining later follows the current loop position. Editing, renaming or deleting a scene leaves existing playback on its earlier copy. Choose the saved effect again on each desired output to update it. Once the last copy stops, the next start gets a fresh clock.

These paths are experimental. The Windows hardware check read the actual V3 pairing and opened both notification interfaces on a Mouse Dock V2 Pro. A [macOS test report](https://github.com/remesis/UnSynapsed/issues/39) confirmed mouse and keyboard scans, pairing and removal on that dock with corrected scan and bind addresses. Automated pairing and Wi-Fi tests use synthetic devices.

### Philips Hue

The Philips Hue device page can import named global brightness settings from Synapse without a bridge. **Local profiles** shows each saved level. To use one, open **Entertainment areas** with streaming stopped, select an area and choose **Copy profile brightness**. An off profile sets the draft to 0% and keeps its original level in the library. Check the level and choose **Start streaming** when ready. The import leaves bridge keys, individual lights, area assignments and effects alone.

Choose **Devices & Modules > Wi-Fi lights > Philips Hue** or **Add WiFi Device > Philips Hue**. Enter a Hue Bridge v2 address on the same local subnet. Press the physical link button and choose **Pair**. Turn lights on or off, then adjust brightness, white temperature or color where available. Changes are sent when you release the control. The focused **Lights** tab checks for changes from other apps about every five seconds while you’re idle.

For a room effect, create an Entertainment area in the Philips Hue app first. Open **Entertainment areas**, select the area and an effect or compatible saved Studio scene, then choose **Start streaming**. If the bridge needs a new streaming key, disconnect and pair again using its link button. The effect keeps running when you close the panel. Choose **Stop** or exit UnSynapsed to end it.

UnSynapsed remembers the last area on each bridge and each area’s effect, static color and brightness. When you reconnect, review those choices and start streaming when ready. If you delete a scene, choose another effect for the area.

Pairing uses direct HTTPS. UnSynapsed checks the Signify certificate chain and bridge ID and pins the paired certificate. On Windows, **Remember bridge** stores the key in Windows Credential Manager. Enter the same IP and choose **Use saved key** to reconnect. **Disconnect** ends the session. **Forget saved key** removes the local copy only. Other platforms keep the key in memory for the session. See [Hue v2](https://developers.meethue.com/new-hue-api/) and [individual light resources](https://www.openhue.io/api/openhue-api/light).

### Bluetooth

Pair the device in system settings. In UnSynapsed choose **Devices & Modules > Scan paired Bluetooth**, select the device and choose **Read controls**. A dash means no current reading. Only supported connections can select stored profiles. Use USB or a compatible receiver for uploads.

| Device | Controls over Bluetooth |
| --- | --- |
| Mice | 26 connections support battery readings and sleep timers. Nineteen also have a low battery threshold. Bluetooth power settings use their own profile keys. |
| Keyboards | 14 connections report the battery. Thirteen offer built-in lighting presets when the keyboard reports compatible effects. Pro Type has white LEDs. Pro Type Ultra offers battery readings only. |
| Chroma Wireless ARGB Controller (`0F2D`) | Choose a preset for each channel the controller reports. Use USB to configure port lengths or stream lighting. |
| Kraken Kitty V3 BT (`05AA`) | Read the battery and charging state. Use **Settings > Devices > Device firmware > Read installed firmware** for the version. Connect by USB for audio settings. |
| Other supported Kitty headsets | Adjust brightness and sleep timers. On `0309`, `0530` and `0534`, use **Read controls** to check the [playback and microphone EQs](controls.md) before choosing a preset or editing Custom. |
| Head Cushion | Change brightness when all zones agree. The **Effects** selection stays in the local profile. |
| Wireless Control Pod | Use **Read Control Pod** for battery and mode information. Pairing and switching to Audio mode require an explicit action. |

**Performance > Bluetooth DPI** shows the table for profile 1 on supported mice. A different active slot may have different DPI. Edit an existing stage when profile 1 is active and all five stages pass verification. A shorter or unfamiliar table is read-only. Use USB or the receiver to change the stage count. Bluetooth DPI edits require a fresh read and never replay on reconnect.

#### Headset playback from Studio

This manual beta is limited to paired headsets `0309`, `0530`, `0534`, `0562`, `057E` and `057F` with a recognized edition. Studio itself keeps their drawings offline. Playback uses the existing Bluetooth connection on the selected headset’s **Lighting** page.

1. Select **Spectrum Cycling** on the headset and raise brightness above zero. Close other lighting apps. Scan paired devices, choose the correct headset and read its controls.
2. Expand **Headset playback from Studio** and choose **Open Studio**. Select one or both lights on this headset in the drawing and save a timeline. Use visual layers without live inputs. The other devices in a timeline stay unchanged. An unselected light on the headset may go dark during playback.
3. Return to the headset’s **Lighting** page, expand the same section and choose the timeline. **Check lighting** reads the current settings. It never selects a preset for you.
4. Watch the headset and choose **Test colors once**. This sends dim red and blue for about two seconds. Wait for Spectrum Cycling to return. The headset can report the mode, but it cannot confirm the displayed colors. Only tick the box if you saw both colors on the intended headset and the original effect returned.
5. Choose **Play** within 30 seconds of the test. Expect up to two updates per second. Use **Stop** on the headset’s **Lighting** page before switching controllers or disconnecting. During this playback, automatic Bluetooth battery checks in the same workspace pause. To scan paired devices again, wait for the color test to finish or stop the timeline, then repeat the scan.

The app verifies the same connection, edition, brightness and mode before attempting to return to Spectrum Cycling. A disconnect, power loss or another controller can prevent restoration. If the lights stay in streaming mode, close other lighting apps, reselect Spectrum Cycling using the headset’s normal controls and read the settings again. There is no scheduled playback, game link, automatic retry or resume. These checks have been simulated. Displayed colors, timing and recovery require confirmation on your hardware.

### Other device families

- **Naga Epic Chroma** on the cable or original dock flashes its scroll wheel for a low battery. Choose 5%, 10%, 15%, 20% or 25% in **Power**. Older profiles keep their original threshold until you change it.
- **Naga Epic Chroma** can report 10,800 seconds (180 minutes) even though the [Synapse 2 slider](https://dl.razerzone.com/master-guides/NagaEpicChroma/NagaEpicChromaOMG-ENG.pdf#page=24) runs from 1 to 15. UnSynapsed labels this as a device reading after two matching replies. The actual time before the mouse sleeps is unknown. Reconnecting leaves it alone. You can set 1–15 minutes, but you cannot use the editor to put the unusual value back.
- **Blade Pro (2014) and DeathStalker Ultimate** have ten programmable [Switchblade keys and an LCD trackpad](switchblade.md). Key assignments run locally. Open **Display** to send key icons or a trackpad image.
- **Turret** for Xbox One (0904) and Gears of War 5 (0A21) use one receiver for the mouse and keyboard. Wake each to see its own controls, battery level and charging status. Connecting one by cable leaves the other on the receiver. To check an Xbox One kit without writing settings, use `UnSynapsed --read-controls 0075 --via 0904` for the mouse and `UnSynapsed --read-controls 023E --via 0904` for the keyboard. **BlackWidow V4 Low-profile HyperSpeed** and **Joro** have battery readings over USB and their receivers. If the reading is missing, wake the device and select **Refresh**.
- **Kraken Tournament Edition (2019)** needs its USB Audio Controller (`1532:0520`). Use **Mic** for sidetone and microphone level. Under **Sound**, select the system playback channel for Game or Chat when both are available. The physical controls adjust bass and Game/Chat balance. The analog headset alone has no USB settings. THX Spatial Audio processing requires separate software.
- **BlackShark V3 and V3 Pro** can store EQ presets over supported wired and receiver connections. Under **Sound > Audio Equalizer**, check **Onboard EQ** if the headset reports that switch. Selecting a different preset sends the ten gains already stored in that position, including your edits. UnSynapsed checks the active position, the two affected curves and the footstep bands. Choosing a preset or editing a band turns the switch on. Reordering the preset list and opening a linked game leave the switch alone. If you see **Editing the local equalizer**, select **Read controls** before editing the headset. If a change fails, use **Copy device report** before another edit. The report can show which EQ step failed and whether the previous table was verified. A successful refresh alone does not confirm an edit.
- **Spatial Audio** processes the demo and audio routed through UnSynapsed. It leaves the Windows spatial sound setting, including Dolby Atmos for Headphones, alone. For other audio, select a separate playback source and choose **Start local monitoring**. On Linux, you can also choose **Start app audio** and route the application to the UnSynapsed output. UnSynapsed does not install a system-wide THX driver.
- **BlackShark V3 X HyperSpeed**, including the PlayStation and Xbox editions, reports battery percentage and charging status over a USB cable or HyperSpeed receiver. A dash means the app could not read the charge. Wake the headset, check its connection to the receiver and select **Refresh**. Bluetooth and Xbox console mode are excluded. USB controls also include Do Not Disturb, power saving and 15, 30, 45 or 60 minute timeouts.
- Selected **Leviathan V2, Nommo V2 and Seiren V3** connections use numbered lighting reports. **Clio, Clio X, Kraken Kitty V3 BT and Barracuda V2 X** have battery, power saving after silence and timeout controls on specific USB connections. Other connections can have different controls.
- **[HyperBoost](hyperboost.md)** on Windows and Linux pairs a compatible Blade 16 with one powered Laptop Cooling Pad. Use **Performance > Start HyperBoost…** on AC with automatic laptop fans. Stop the session before disconnecting the pad.
- **CPU Boost** is a separate preset on supported Blades. With the recommended adapter connected, choose **Performance > Plugged In > Custom > CPU > Boost**. You can set the GPU level independently. This preset works without a cooling pad.
- **[Custom](blade.md#custom-processor-presets)** on controllers 02C5, 02C6 and 02E0 allows High on one processor at a time. Lower the current High preset before raising the other. **[Battery Saver](blade.md#battery-saver)** on 2025 models checks installed firmware. You can still return to Balanced if the check fails.
- **Laptop fans** have separate plugged-in and battery settings. A filled choice is in use on the laptop. An outlined one is saved but not in use. Check **On device** for the active mode and target speed. A mode change starts in Auto. Once the laptop reports its new limits, use **Review fan speed** to apply a saved target. **Follow power changes** runs the saved settings and curves while UnSynapsed is open. On Windows and Linux, check **Display** or **Performance** for the refresh rates the operating system reports for the built-in panel.
  - Wayland display controls use Mutter on GNOME, KDE’s output management on Plasma or the compositor’s wlr-output-management protocol. Choose a listed rate at the current resolution. A preview reverts unless you keep it. Mirrored, ambiguous or unsupported outputs may need the desktop’s own display settings. Color profiles depend on the system color manager.
  - **Native Display Mode** changes a dual-mode panel’s resolution at restart. A single native mode is a valid result. The [2024 Blade 18](https://www.razer.com/newsroom/product-news/introducing-razer-blade-18-2024) has separate panel options. Use the normal refresh-rate selector on that model.
- **Power adapter** warnings show the connected and recommended wattage when the laptop reports both. If a mode or manual speed is unavailable, reconnect the recommended adapter and refresh. Compare the requested speed with the measured RPM after the fans settle.
- **Battery Health Optimizer** supports limits from 50% to 80% in 5% steps on compatible laptops. Where available, the one-time full charge lets you charge to 100% without changing the saved limit. If only the limit can be read on a model with this option, the limit stays visible and read-only. Choose **Read controls** to check again.
- **Max fan** overrides normal fan speeds on some laptops. If **Max** is filled under **Fan control**, plug in the laptop and choose **Auto** or **Turn off Max fan** in Custom mode. If the override status is unavailable, refresh before changing modes or fan speeds.
- **Laptop Cooling Pad** needs external power and its physical power button on. Open **Performance** and read the pad. Selecting a preset or **Fan off** takes effect immediately after a valid read. In **Fixed RPM**, drag the speed slider and release to apply, use **−** or **+** for 50 RPM steps, or choose **Reset speed** to restore the selected preset’s default. Switching between RPM and % only changes the display. Use **Refresh** after pressing the pad’s fan button.
  - The gauge shows the reported target. The pad has no tachometer readout. Some pads report a firmware preset and a separate software target. Neither tells you which is active, and an **Off preset** alone cannot tell you whether the fan is spinning. If the pad reports an unknown setting, review and confirm the first change. **Smart Fan Curve** always requires review and one verified setting to restore.
  - Switch between °C and °F for the chart, curve and session readings together. The [cooling dashboard](cooling.md) identifies where each reading comes from. See the [Razer guide](https://dl.razerzone.com/master-guides/RazerSynapse4/LaptopCoolingPad-00003907-en.pdf#page=18) for preset and curve controls.
- **Other cooling controls** vary by connection. The PWM PC Fan Controller reports speeds and runs fan programs on selected ports. Core X V2 supports automatic control and temperature curves. Supported Hanbo coolers report temperature and pump RPM. Check the temperature source and fan connections before starting a session.
- **USB headsets and receivers** expose different subsets of brightness, sleep timers, indicator lights, sidetone and Do Not Disturb. On supported Kitty headsets, **Cosplay Mode** has its own stored effect. It stays separate from the lighting used with the computer. Some receivers briefly enter remote control mode to read sidetone. The app attempts to restore the original mode even after a failed read. Close other controllers first.
- **Microphone and mixer controls** depend on the device. Windows endpoint controls require a uniquely identified adapter and [hardware volume or mute support](https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nf-endpointvolume-queryhardwaresupport). On 64-bit Linux, **USB microphone** controls the matching adapter's ALSA capture switch or volume. A separate system fader may also appear. USB levels snap to the nearest hardware step. The app leaves unequal channel levels alone. The Seiren V3 Mini has a separate HID mute command. The Audio Mixer has individual lighting and processor controls plus a separate local mixing session.
- **Seiren V3 Chroma** (`056F`) exposes a [High Pass Filter](https://dl.razerzone.com/master-guides/RazerSynapse3/SEIRENV3CHROMA-00001391-en.pdf#page=16) under **Mic → Microphone**. UnSynapsed checks the [device profile and filter state](https://apps.razer.com/synapse/products/1391/mw/6259.a7744a1029eee857543d.js) before each change and reads it again afterward. If the firmware cannot confirm the state, the setting stays unavailable. Imported preferences require an explicit change. Reconnecting never applies this filter.
- **Ripsaw HD** has separate monitoring levels and mute switches for Master, PC, HDMI and Mic in **Setting → Audio Monitoring**. If the card reports levels but cannot confirm its mute settings, you can still adjust the four levels. Mute a channel to silence it without losing its level. Moving the level while muted sets the volume you will hear after unmuting. These switches control the card’s monitor mix. They leave the PC microphone alone. Check the recording in your capture software before relying on silence. The app never reapplies these settings on reconnect.
- **Headsets** can restore confirmed settings such as vibration intensity on reconnect. Some receivers also detect a wireless wake. For settings the headset manages itself, such as a firmware EQ bank, UnSynapsed reads the current value. See [what happens on reconnect](#what-happens-on-reconnect).
- **Cameras** expose supported driver properties and selected framing, image and exposure controls. The Kiyo Pro Ultra can also store a watermark position while the watermark is hidden. Automatic settings can disable a manual slider. **Gamepads and arcade controllers** use supported PC connections for polling, D-pad, stick, sleep and mode controls. Console connections can differ.
- **Stream Controllers** require an available USB serial port for firmware and screen brightness. Close Loupedeck before reading those controls. The app checks serial number and firmware before sending brightness levels 1–10. It reports command acknowledgment only. There is no brightness readback or automatic restoration. Windows users can also [review profiles in a running local Loupedeck app](controls.md#stream-controller-profiles).
- **ASRock B550 Taichi Razer Edition** on Windows and Linux requires a matching system board and USB controller. In **Customize**, select **Read controls**. For ARGB 1 and 2, check the configured LED count, name the header and arrange fans or a strip with up to three bends. Each dot represents one LED in header order. A gray drawing can indicate that the static color is unavailable. The layout must match the reported count before you can **Save locally**. A different count leaves the saved layout intact until you replace it. Imported layouts never determine which headers are present. In **Lighting**, temporary color changes are limited to independent ARGB headers already in static mode. Synchronized colors and ambiguous counts, including 30 LEDs, are excluded. The editor never writes LED counts or commits firmware settings.

See [daily controls and sessions](controls.md) for audio, lighting, display and cooling workflows. The [catalog audit](catalog-audit.md) lists coverage and testing limits. A local preference may have no corresponding hardware command.

### Profile menu

Choose **…** beside the profile name to add, import, link, rename, duplicate, export or delete a local profile. **Add** and **Duplicate** open a new local copy for editing. Press Enter to keep a name or Escape to cancel renaming. **Export** starts with the selected profile and its macros. **Import** opens a profile file. Use **Import Razer profiles** for migration from Synapse.

Where available, **Reset** lets you clear both assignment layers or all settings for the selected local profile. Your macro library and onboard slots stay intact. **Settings > Profiles** manages local copies even when the device is disconnected.

### Checking a save

A named profile can save on your computer even when the device is asleep. Check the result after you release a slider or save an assignment.

| Message | What it means |
| --- | --- |
| Saved on this computer | The change is in your local library. To run a local assignment, keep UnSynapsed open or in the tray. |
| Active while UnSynapsed is running | The app is managing a rule, such as switching polling rates when a game opens. |
| No device write needed | The edit only changed an app preference, or the setting already matched. |
| Device confirmed | The device reported the requested value. |
| Onboard slot is active | The device reported the requested slot after switching. |
| Verified in onboard slot | The app checked the setting in the numbered slot. Other slots keep their own settings. |
| Live change verified | The active device setting matched. Switching profiles or reconnecting can replace a live setting. |
| Sent to the device | The command went through, but the app could not verify the value. Check the device before retrying. |
| The requested change was not sent | A check stopped the write. Review the connection and active profile. |
| Could not confirm the change | The outcome is uncertain. The device may have accepted a change even if the reply timed out. |

If the device reports a different value, compare the requested value with the reading. For example, a receiver can be running at 500 Hz while the selected slot still holds 1,000 Hz. These are configured rates. Measuring how many movement reports reach a game requires a separate test.

Choose **Read controls** where offered to check again without repeating the edit. A failed activation does not replace the profile that UnSynapsed remembers for the next launch. If you switched slots, changed a side plate or moved to a different connection, check the active device and profile first. You can also [copy a device report](#copy-a-device-report).

### Comparing a profile with the device

Open **… > Profile status** beside the profile selector. Pick a count to filter the list. A field can have more than one label. Viewing the list leaves drafts, assignments and reconnect permissions alone.

- **Changed** includes drafts and differences between a saved value and the last reading. **Pending** includes unsaved edits and changes that still need review.
- **Saved** shows the local profile. **On device** shows readings from the current connection. **Onboard** shows values read from storage, including a separate desktop rate on supported receivers. A matching profile name is insufficient to verify a slot.
- **Firmware** marks settings that start from the device. **App** identifies a rule or effect managed by UnSynapsed.
- **On reconnect** shows confirmed settings eligible for another check. **Shared** means the setting can apply across profiles on that device. Disabled, unsupported or unconfirmed changes do not acquire approval here.

Use **Read controls** or refresh the device after changing connections, controllers or slots. For a full slot comparison, open **Onboard profiles** and review the destination before saving.

### What happens on reconnect

UnSynapsed remembers the profile you activated on this computer. When you reopen the app or reconnect a recognized device, it checks the device and the active slot before restoring supported settings. On controllers that manage their own profiles, the controller chooses the active slot.

- **Local profiles** can resume compatible live controls without taking up a slot. Imported profiles, previews and unconfirmed edits stay local until you activate or apply them.
- **Linked profiles** can switch back to a known slot. Edits you confirmed for that slot can update it again if its contents have changed. If a mouse reports a blank identifier for a named slot, UnSynapsed skips automatic replay. Check the slot before applying changes again. A missing macro still needs approval to upload. A full profile transfer still needs review.
- **Device settings** such as an idle timer can apply across profiles. A profile switch alone does not reapply those settings. Firmware-managed controls keep their current device values.

On supported dual-link receivers, waking the mouse or keyboard can reset a static color to Spectrum even though the USB receiver stayed connected. While UnSynapsed is running, it checks the receiver for sleep and wake when it has a confirmed static color for the current profile. After a verified wake, it restores only zones that returned to Spectrum. A timeout, another color or a custom lighting stream won't trigger a write. To let another app control lighting, disable lighting management in Settings.

Some mice share a low-battery threshold across cable and receiver connections. Changing it on one connection cancels a conflicting restore on the other. Each connection keeps its own polling rate.

For example, a mouse with two stored profiles can open on your work profile on one PC and your gaming profile on another. Each computer keeps its own preference. Both computers share the physical slots, so an edit saved to the mouse travels with it. Use separate local profiles or separate slots to keep different configurations independent.

On supported catalog pages, open **?** to review **Restore profile settings on reconnect** and **Restore device settings on reconnect**. A setting appears after a successful edit. Reconnecting checks for differences once. A regular refresh reads the device. The global lighting opt-out still takes priority.

### Editing a catalog device

1. On **Customize**, select a view, Standard or Hypershift, and an input. Open the assignment editor or use **… > Import Razer profiles**. The importer matches the panel, layer and model, resolves named macros and reports skipped values. The selected product determines which settings can be migrated.
2. Use the profile menu to create, duplicate, rename, select or remove local profiles. Selecting a profile linked to a slot on a connected device can activate that slot. Button assignments follow the model. Polling and brightness can differ by connection. Offline starting values are examples. **Save local edits** stores preferences such as EQ and color. **Save to profile** stores a setting in the selected profile. Neither operation writes to hardware or starts local playback.
3. To edit live settings, exit other controllers and choose **Read controls**. Click a control or release a slider to send the change. **Load saved value** previews a stored setting. Use **Write preview to device** to send it. Expand **Saved model preferences** to inspect imported fields that share a panel with hardware controls. A saved value for this connection takes precedence over the model preference. Calibration, write-only controls and replacement of custom lighting can require confirmation. Writing DPI stages or dynamic Chroma zones requires a valid device read. Each connection exposes its own subset of polling, sensor, power, scrolling, gaming mode, lighting and receiver options.
4. On a compatible mouse, opening a button requests its current assignment. **Save** updates the local profile and writes the button after checking it again. When activating a local profile, supported mice can use a DPI clutch assignment within their sensor limit. Holding the clutch temporarily changes sensitivity. With no verified reading, **Save locally** changes only the profile. Use **Read button** to retry. A live mouse assignment requires a matching onboard macro. To upload missing macros or store keyboard assignments, use the memory chip.

Press **Esc** before releasing a live slider to cancel the drag. If you switch windows during a drag, check the value when you return. Start a new drag to send a change.

Quick Effects uses the device’s built-in effects when available. If a device accepts custom frames and has a verified LED layout, Studio can play additional linked effects. Look for **Software-based** next to the playback and frame rate controls. Stop playback to restore the previous native effect. Optional startup playback applies only to the saved connection and profile. Effects that need live screen, audio or input data require a manual start.

Under **Lighting → Quick Effects**, supported **Breathing** and **Starlight** effects can use two colors. Clear **Random color** and select **Color 2**. Choose the colored square to open the picker, or use **Tab** to focus the hex value and **Enter** to open the swatches. Type a six-digit hex color and choose **Set** to apply it.

When both the cable and receiver support a mouse’s low battery threshold or sleep timer, changing that setting updates both entries in the local profile. Wired and wireless polling rates stay separate. On older mice, an existing sleep timer can include seconds. The editor displays the exact time until you choose a new whole-minute setting. If a power setting or polling rate differs after a refresh, use **Apply saved** to send just that value to the current connection.

On supported high-speed connections, open **Performance**, read the current desktop rate, choose a different full-screen rate and confirm **Start switching**. This rule covers all full-screen apps. A confirmed rule can resume for the same device and profile when the app restarts or the device reconnects. **Stop switching** clears the rule. On normal exit UnSynapsed tries to restore the desktop rate only if the current rate still matches its temporary override. Check the live rate after an interrupted connection.

A failed read after submission can still mean a change took effect. Check the device before retrying. See [hardware checks and limits](#validation-and-limits) for the models and operations tested on physical devices. The [contributor guide](adding-a-mouse.md) explains the sources and how to register more controls.

### Test a USB controller

In **Devices & Modules**, select a gamepad or arcade controller and choose **Test inputs**. On a model with settings, you can also open **?** for the Overview page. Select **Start test**, then press buttons and move the sticks, triggers or directional switches. Highlighted numbers show pressed buttons. Axis percentages run from the minimum to the maximum reported by the system. The numbers follow the system's input order and may differ from the printed labels. A driver can combine controls or omit extra buttons.

On supported PC connections, **Customize**, **Triggers** and **Thumbsticks** also have a [focused test next to the relevant settings](controller-input.md#test-while-adjusting-a-controller). If the driver supplies only numbered controls, you can identify them for the current test. **Sensitivity Clutch → Assign a control…** opens the regular button assignment review.

Choose **Stop test** to finish. Changing tabs, switching apps or disconnecting the device also ends the test. The test discards its temporary labels and readings and sends no calibration, mapping or vibration commands.

A [USB ID](controller-input.md) can identify a controller even when the system provides no readable controller input. This includes older models such as the Serval, Raiju, Panthera and Wolverine Tournament Edition. Connect one controller of that model, check that your system recognizes it as a game controller, then choose **Rescan USB**. Windows requires a matching Windows.Gaming.Input controller. Linux requires read access to a separate gamepad input node. On macOS the test uses an existing Input Monitoring grant and a matching USB gamepad or joystick interface. It never requests permission. The test is unavailable over Bluetooth and on the Wolverine V2 Pro in PC mode (1010 and 1011).

### Audio and haptics

Under **Settings > Audio > Audio devices**, you can set separate priorities for playback and microphone devices. [Automatic audio switching](automatic-audio-switching.md) follows the first available device in each enabled list while the app is running. The **Gaming Mode** card can override those choices temporarily while a non-excluded fullscreen app is in the foreground, independently of keyboard Gaming Mode.

- On Linux, headset volume and mute can use `pactl` or native PipeWire with `pw-dump` and `wpctl`. Uneven channel levels use `pw-cli` to preserve your balance. The app checks which USB device owns the output or microphone before adjusting it.
- For mic EQ and local enhancements in games or calls, see [Linux audio for other apps](controls.md#linux-audio-for-other-apps). If playback EQ cannot read the receiver, check [USB audio permissions](#usb-audio-permissions).
- **Leviathan V2 Pro** uses USB for subwoofer level, soundbar or headset output, input source and audio modes. **Static** stays unavailable until the soundbar reports a compatible lighting zone, its effects and the current setting. If a control remains unavailable, exit UnSynapsed from the tray, close other device controllers and run `UnSynapsed --read-controls 0548`. Include the full error, operating system and firmware version if known in your report.
- On supported **Wolverine** PC connections, open **Individual motors** to adjust or mute each motor. The main strength slider changes all four together.
- On the **Kraken V4 Pro**, choose an **Audio-to-Haptics** preset and adjust its intensity separately from the main haptic settings. If **Audio-to-Haptics Intensity** is unavailable, wake the headset and select **Read controls**. If the error returns, include the short `8C/89` message and whether you used the USB cable or OLED hub in your report.
- In **Power**, the **Soma Chroma** and **Soma Sensa HD Haptics** timers use computer inactivity. **Soma Pro** uses time without audio playback. Choose 20, 30, 40, 50 or 60 minutes. Wake behavior and how the chair treats a suspended audio stream still need device testing.
- For **Freyja** on its USB receiver, **Soma Pro** and **Soma Sensa HD Haptics**, enable haptics and check each zone’s strength before testing. **Start audio pulses** responds to bass hits on the default output. Hiding the window stops the pulses. On Linux the audio monitor requires `pipewire-pulse` or PulseAudio.
- [Game haptics](game-lighting.md#game-haptics-on-a-usb-seat) can play short sequences of those same zone pulses when a compatible native game sends a named event. Save a pattern on the selected seat and explicitly enable a live session for up to 15 minutes. The app does not load Sensa files or change your intensity settings.
- **Impact pulses** on these three USB connections can respond to sudden sounds on an output you select. Stop other seat haptics, start [Audio Meter](#audio-meter) with **Energy colors** and finish calibration. On the seat, check that haptics are enabled at level 1–3 of 6. Choose a zone set to 1–50%, check the output and levels and use **Start impact pulses**. Any app playing on this output can trigger a pulse. This experimental detection can miss impacts or mistake other sounds for them.
- Each possible impact can send one fixed zone test, up to four in ten seconds. Gain stays unchanged. **Stop impact pulses** leaves the meter running. **Stop Audio Meter** ends both. The pulse session ends after 15 minutes, on meter loss, a reported overload, device removal or an intensity change. If the window stops updating for half a second, start pulses again even if the colors continue. Pulses already sent finish on the device. There is no automatic restart or confirmation that a pulse was felt.

## First launch

UnSynapsed checks your system language preferences once and chooses the first [supported language](../README.md#supported-languages), falling back to English. Use the flag in setup or beside the nine-dot menu to change it. The app saves your choice locally. Product names and the names of your profiles and macros stay as they are.

Start on **Connected hardware**. Choose **Continue to Dashboard** to start fresh, even if no devices are connected. If **Experimental features** appears, you can review what is available for your devices and open **About feature labels**. Viewing this list leaves your settings unchanged. You can reopen setup under **Settings → Profiles → Open setup**.

To bring over existing settings, choose **Import profiles and macros…**. You can **Skip for now** and reopen setup later. For a Synapse 4 database, select **Device profiles**, **Macros** or both. Device profiles include the macros their button assignments need. Selecting **Macros** also imports supported standalone macros with their original names where possible. New macros from the database keep their folders and creation dates when available. Importing again preserves your local organization.

On Windows and macOS, opening the import step checks the current user’s AppEngine database location. The importer reads unsynced edits and skips deleted profiles. If a local edit is incomplete, it uses the last complete synced record. On any platform, choose **Use a backup** if a database was detected. Browse to a local file or folder, drop it into the import step or paste its full path.

- Use **Choose folder…** for a copied database folder containing `CURRENT`. For a folder of [macro exports](#importing-macros), select **Macros**. Open individual profile files separately.
- Use **Open a profile** and **Device profiles** for a `.synapse4` or `.unsynapsed` file. Choose profiles and assigned macros in the file review. A `.unsynapsed` file includes the dependencies of selected assignments.
- Use **Open a macro file** and **Macros** to review standalone macros, including a `.synapse4` file containing only macros. For an installed macro library, select its name.

A `.synapse4` file can contain both profiles and standalone macros. Choose one review at a time. To import the other group after setup, open the file again from **Settings → Profiles → Import file…** or **Macro → … → Import**.

To import [Synapse 2 assignments](#migrating-from-synapse-2) or [Synapse 3 profiles](#migrating-from-synapse-3), finish setup and open **Settings > Profiles > Migrate Synapse 2 or 3**. You can import macros alone during setup. For a `.unsynapsed-backup` file, use **Settings → Profiles → Portable backup → Preview restore** after setup.

Choose **Review import**. If a file review appears, check your selections and [conversion options](#importing-macros), then choose **Review**. **Cancel** returns to the source. In the preview, use **Back** to change the source or selections. Setup can skip unsupported records or offer one category when it cannot read the other. Check the counts, warnings and renamed entries, then choose **Import** to save locally. Your source files and devices stay unchanged. Keep Synapse and a backup until you have verified your assignments and playback.

For an installed or copied database, select individual profiles by device in the preview. If several accounts have profiles, **Select one account** narrows the selection across devices. Each account has an anonymous number for this preview. The app keeps account IDs out of your library. Larger lists support search by profile, account label, device, model ID or macro. The row number distinguishes profiles with the same name.

Synapse stores named macros in a shared cache. If you selected both categories, changing the profiles or their assignments clears **Include all named macros**. Turn it back on to include standalone macros from the whole cache. Unchecking an assigned macro drops those assignments in that profile. Macros called by another selected macro still come along.

Choose **Update preview** after changing a selection. The app uses the same snapshot, recalculates name conflicts and checks for macros with matching actions again. A previous match may now refer to another source, so make your reuse choices after choosing the profiles. An unchanged local profile stays selected.

Profiles, assigned macros and macro folders are read together. If a log or a linked file changes during the read, UnSynapsed retries the full snapshot up to twice. If the database keeps changing, quit Synapse and restart the import.

### Copy a Synapse 4 database from Windows

Exit Synapse and copy this entire folder, including `CURRENT`, to the destination computer. Keep the copy private.

```text
%LOCALAPPDATA%\Razer\RazerAppEngine\User Data\Default\IndexedDB\https_apps.razer.com_0.indexeddb.leveldb
```

If you see `https_apps.razer.com_0.indexeddb.blob` beside the database, copy that folder too. Keep the two folders together so setup can read large records.

### Copy a Synapse 4 database from a Mac

Quit Synapse. In Finder, choose **Go > Go to Folder** and paste this path.

```text
~/Library/Application Support/Razer/RazerAppEngine/User Data/Default/IndexedDB/https_apps-mac.razer.com_0.indexeddb.leveldb
```

Copy the entire folder containing `CURRENT` and the adjacent `https_apps-mac.razer.com_0.indexeddb.blob` folder if present. Keep both original names. This location follows the [Mac preview](https://www.razer.com/synapse-4-mac) with AppEngine 4.4.25.194. Other builds may use another location. If setup finds no compatible store, choose a private copy or an exported profile or macro file.

### Review the copy on any platform

On the destination computer, open **Settings → Profiles → Open setup** and choose **Import profiles and macros…**. If a database is already detected, select **Use a backup**. Drop the `.leveldb` folder or paste its path, then choose **Review import**.

The **Import Razer profiles** buttons in Settings and on device pages also let you choose the source before reading profiles. Choose **Use detected database** if available, or drop the copied folder or paste its full path and select **Import** to read it. A catalog device page imports only the selected model. The dedicated mouse and dock profile menus use the same all-device import as Settings. Review the changes and choose **Import** to save them locally.

## First run on a Naga V3 Pro

1. Back up settings you care about before changing controllers. Synapse can replace the mouse's onboard macros and live settings when it starts or switches profiles.
2. Pair the mouse to the dock ahead of time, or use the mouse's cable or bundled receiver. Wake the mouse. Exit other apps that control it before making changes.
3. Launch **UnSynapsed**. The dashboard and selectors show each saved profile name while the editors read current settings from the hardware. Choosing a linked profile can switch the mouse to its stored slot. Choose **Preview without switching** to inspect it first. The **Refresh** arrow checks devices and current settings while keeping unsaved edits. A dock must report exactly one connected mouse matching a supported model before the app can configure it.
4. Select **Naga V3 Pro → Customize** and choose a plate. Opening Customize reads assignments for both layers. Use the button left of **Standard** to refresh them. Select a key or label and choose an action. **Save** updates the selected button and any named profile you are editing. A local preview leaves the mouse unchanged. When editing the active linked profile, Save also updates its onboard button assignment. Standard left click stays available even with the side plate removed. When a Synapse profile assigns a macro to that button, import keeps the other supported settings and puts the macro in the library if it can be read. Assign it to a different button in Customize. The six-button rows read 6/1, 5/2 and 4/3 from top to bottom. On the two-button plate, Mouse Button 5 sits above Mouse Button 4. **Saved setting** restores a button from the active onboard slot.
5. Under **… > Device options**, choose **Save local profile** to name and save your edits locally. Loading a profile populates the editor. Before applying a full profile, UnSynapsed checks the selected connection, onboard slot, stored and live lighting requirements, sensor settings, polling, wheel, power and requested assignments. These checks run before the first macro allocation or setting change. Hardware commands run in order. A disconnect or a later failed check can still leave earlier changes in place.

On the Naga V3 Pro, the [lockable ring finger button](https://www.razer.com/gaming-mice/razer-naga-v3-pro) sits beside right-click. Unlock the physical switch, then choose **Customize → top view** and select the fourth label on the right. HyperShift is the default action.

### Storing profiles on the device

If a mouse returns the same layer number for Standard and HyperShift, UnSynapsed checks the assignments independently. A button listed under **Kept locally** stays untouched on both layers. You can still confirm the other changes. If any reply changes during the check, the save stops.

If **Cycle up profile** is skipped on a Basilisk V4 Pro with its original receiver or a Naga V2 Pro connected directly, you can restore the factory assignment to **both** layers. Only do this if you want to replace both actions.

1. Choose **Preview without switching** for the local profile. In **Customize**, select the profile button and save **Profile > Cycle up** locally on **Standard**, then on **HyperShift**.
2. Open the memory chip and choose **Review save** on the intended slot. Check that the review explicitly lists both assignments before saving. A message that both replies already show Cycle up means the app will leave that button alone.
3. If a save stops partway through, review the same slot again. The app checks both layers before sending any remaining change. A single-layer edit still needs independent readings.

Open a supported device and choose the memory chip beside its profile menu to see the active slot. Select a linked profile to switch to that slot. Selecting an unlinked profile loads its local settings and activates compatible live controls. A one-slot model can remember a configuration but cannot cycle.

**Free profile slots** uses the list read from this device. An unnamed profile still occupies its slot. A controller with fixed presets shows only the number it reports. Gaps in its numbering cannot hold new profiles. On the Naga V3 Pro, choose **Review** to read the list. Space for onboard macros is separate.

Check **Available without UnSynapsed after saving** before you confirm. Expand **Button assignments** for each layer. A stored shortcut keeps sending its keys when the app closes. If those keys trigger an app action such as opening a program, keep UnSynapsed running for that action. The mouse’s in-game polling and display rules also need the app.

If **BlackWidow V4 Pro** shows **Unexpected profile count**, select **Refresh**. The app leaves the slots untouched if it cannot verify the list. If the error persists, include the line beginning with `028D` in your report. It shows the device's capacity, occupied count and a short list of numeric IDs without profile names.

To copy an existing profile to a file, choose **Export…** beside an occupied slot or **Export slot** in the dedicated mouse editor. Review the settings, assigned macros and any skipped items, then pick a folder for the `.unsynapsed` file. This reads the slot without activating it or creating a local profile. Use USB or a supported receiver. A file contains the portable settings the device exposes, so keep the original until you’ve checked the import.

If a mouse reports the same layer for Standard and HyperShift, the exporter checks the other buttons in that slot. When it can verify only part of the layout, it lists each skipped button and leaves both of its assignments out of the file. Check that list before using the export as a backup. If it cannot verify any assignments, the export stops.

To write a profile to the device, follow these steps.

1. Save assignments and settings locally. For a programmable switch, choose **Profile** and a supported action such as **Cycle up** in each profile you want to cycle through. Some devices use a built-in shortcut or physical switch instead.
2. Choose **Review save** beside the destination slot. Check the assignments, settings, exclusions and named macro uploads. An occupied slot keeps its name and untouched controls. A new slot takes the local profile name. Close other device software before continuing.
3. Choose **Save to device** or **Upload macros and save to device**. The app reads the destination again, writes the reviewed changes and checks the replies. A disconnect can leave partial changes. Refresh before trying again. The app keeps existing macros.
4. Choose **Activate** to switch now. **Activate standalone** also leaves driver mode. When you save another profile, choose a different slot. After closing both apps, use the device's own switch or an assigned profile button.

**Launching a program from a keyboard key** · On a BlackWidow V4 Pro, saving an assignment such as M1 or F12 adds a trigger such as F15 to **App Shortcuts**. Use **Onboard profiles → Review save** to check and store the key assignment, then activate that slot. Keep UnSynapsed running to launch the program. The keyboard sends the trigger and UnSynapsed opens the application. The same shortcut from another keyboard can also open it.

**The mouse still plays the old action** · Some mice can accept a live assignment while the active onboard slot keeps a different one. When UnSynapsed can verify the slot, its link to your profile and both button layers, it can offer to save just the changed button. Cancel keeps your local edit and leaves the slot alone. If the slot is unlinked, use **Onboard profiles → Review save** to check the full set of changes first. Matching names alone do not link profiles.

If a mouse cannot verify a profile’s automatic Quick Effect, the review lists it under **Excluded from storage**. Check that list before saving. A failed read of an explicit zone setting still stops the review.

**Controllers** can keep more profiles on your computer than on the controller. Use a supported PC connection and the memory chip to choose which local profile to save to each slot. UnSynapsed shows only the slots the controller reports, up to four. Use **Activate** to switch now or the controller's own profile button to switch with UnSynapsed closed.

Only the fields in the review are transferred. The review lists local wheel, special-key and thumbstick assignments separately. These stay in the local profile. An unknown input or an unsupported action on an ordinary key still stops the save. On supported Bluetooth connections, use **Scan paired Bluetooth** to find the device. Bluetooth can list slots and select an occupied one on multi-slot devices. Use USB or a supported receiver for storage.

On keyboards with **Command dial**, choose either direction in **Customize**, pick a preset and select **Save locally**. Review the save with the memory chip. The preset controls both directions together. Saving enables the chosen preset if needed and preserves the order and indicator colors. **Keep the device's current mode** omits the dial from future saves.

### Keypad keymaps

A keymap is a set of assignments inside a keypad profile. Import keeps the active keymap under the profile name. Other keymaps with supported custom assignments or stick options appear as separate local profiles with the keymap name appended. Empty factory maps are skipped.

**Orbweaver, Orbweaver Chroma, Tartarus, Tartarus Chroma and Nostromo** can group up to eight local maps. In **Customize**, find **Keymap** below the diagram. Open **•••**, enter a name and choose **Add keymap** or **Duplicate keymap**. Select a map, edit its keys and save locally. To change maps from the keypad, select a **Standard** key and choose **Switch Keymap**. Pick a number and enable **Switch back on release** for a temporary map. **Next** and **Previous** stop at the ends. Cycling wraps around.

Under **Local key playback**, choose a program and **Enable for this session**, or review the profile in **Linked Games**. The program must have focus. The review includes assignments from every map that a switch can reach. On Windows, macOS and X11, matching keys on other keyboards can also trigger them. Wayland uses the selected inputs. These [classic keypads](legacy-usb.md#laptops-keyboard-docks-and-keypads) keep the maps in UnSynapsed. Switching leaves the device indicators and stored settings alone.

On these five models an unassigned **Hypershift** key inherits its **Standard** action. If **Q** switches maps and you want to type **Q** while holding Hypershift, assign **Q** to that same key on the **Hypershift** layer.

When **Read keymaps** appears next to the active slot, use it to list existing maps. **Switch keymap** changes the active map in standalone mode. A confirmed profile save links the local profile to that slot and map. Switching back selects the linked local profile. A map without a link leaves your editor selection unchanged. Review the map number and assignments before saving. Importing alone never creates or switches maps on the device.

### Sensitivity shortcuts

For a mouse with desktop-only controls, choose **Sensitivity** on a supported button to assign a DPI change, stage switch or clutch. Connect one mouse of that model and keep UnSynapsed running. A clutch restores the previous DPI when released and requires a button you can hold. For on-the-fly sensitivity on these mice, assign a function key in **App Shortcuts** and hold it while scrolling.

### Turbo and wheel steps

Choose **Repeat Scroll** in a direction to start at seven repeats per second, or enable **Turbo** on a key or mouse action. A wheel notch triggers once. Use a button you can hold for repeated scrolling. Existing tilt settings keep their device-specific speeds.

Onboard profiles store whole milliseconds between repeats. The editor shows the interval and approximate rate when rounding matters. Local Turbo runs up to 30 times per second. When combining a shortcut with repeated scrolling, the shortcut releases after 30 ms and the first scroll follows 30 ms later.

Some analog keyboards need part of each onboard assignment for actuation thresholds. The import preview identifies any Turbo key that will not fit. Its local copy stays editable. Change that key to a shortcut or a Turbo mouse action before storing the profile.

### Local playback

For a control marked **Local playback**, choose an action on the **Standard** layer and select **Save locally**. Release the button and center any thumbstick first. UnSynapsed checks the device and starts replacing that input. Keep the app running, including in the tray.

Open **Customize → Local playback** to see which assignments are on. If a keyboard reports both scrolling and volume, turn its wheel once to identify the input. That first turn can still change volume or scroll. If setup fails, the assignment stays saved. Check the message, correct the problem and choose **Retry playback**.

**Preview without switching** opens a profile for editing and can pause input while that preview is open. After you leave the preview or reconnect, automatic playback checks the last profile you activated or saved an assignment to. The editor may still show another profile. Check the profile name under **Local playback**. Editing an assignment in preview leaves it inactive. Activate the intended profile and save that control to approve it again.

**DeathAdder Elite and Mamba TE** · **DPI up** and **DPI down** identify the two top buttons. Their factory actions change the sensitivity stage. After you save a replacement, **Assign a control…** shows the button and its assigned action. You can still find the assignment under **Customized** when playback is inactive.

- UnSynapsed remembers the controls you save for each profile and connection. Playback resumes after a restart or reconnect. Recording and active game links can temporarily take priority.
- **Stop playback** pauses automatic replacement for that device across restarts. Choose **Resume playback** or save a new assignment to start again.
- To activate an older or imported assignment, open it on the active profile and save it. Do the same after changing the actions in a linked macro. Saving one control leaves unrelated imports inactive. Profile previews stay local.
- **Test inputs** is optional. Stop automatic playback first. Select the controls you want to diagnose, choose **Test replacement** and check that the original actions stop. For a wheel, turn each direction once before selecting it. **Enable selected** runs this test selection for the current session. **Keep original actions too**, where available, deliberately allows both actions.
- **Monitor Stand Chroma** and **Handheld Dock Chroma** each have one lighting button. While **Local playback** runs, a single assignment covers a tap and a hold. With playback off or no assignment, UnSynapsed adds no action. To check the button itself, exit lighting apps, try two taps and a three-second hold, and check the light after each release. Repeat after reconnecting. During **Test replacement**, cancel if the original actions still run.
  - On the [Monitor Stand](https://dl.razerzone.com/master-guides/RazerSynapse4/MONITORSTANDCHROMA-00003929-en.pdf#page=7), a tap turns on the lights or cycles effects. Hold for three seconds to turn them off.
  - The [Handheld Dock guide](https://dl.razerzone.com/master-guides/RazerSynapse4/HANDHELDGAMINGDOCK-00003932-en.pdf#page=10) shows a tap to cycle effects. Synapse has a three-second hold action, but the dock’s behavior on a hold with Synapse closed is unverified.

Shortcuts, mouse actions, media controls, disabled buttons and compatible macros are available according to the input and platform. Pair every press with a release. Fixed delays can be up to 60 seconds and random delays up to 5 seconds. A single wheel step has no held state. Commands and program launches never run from local macros.

#### Naga Epic Chroma buttons

On the [Naga Epic Chroma](legacy-usb.md#naga-epic-chroma), open **Customize** on the dock or wired mouse. Choose **12 buttons** for the thumb grid. The dock also has right and middle click, Back, Forward and vertical scrolling. Save the assignments locally. Keep the mouse on its factory button settings.

**To assign wheel tilt**, open the top view and choose **Tilt left** (8) or **Tilt right** (9). Choose a shortcut, mouse action, media key or macro, save it locally and follow the extra action steps below. Each tilt signal counts as a tap. Holding the wheel may repeat it. If the driver sends only ordinary vertical scroll steps, tilting cannot trigger a separate action. The same [tilt controls](legacy-usb.md#wheel-tilt) are available on the Naga 2014 and Mamba RGB.

**To disable scrolling**, select **Standard** in the top view. Choose **Scroll up → Disable → Save locally**. Repeat for **Scroll down** if you want both directions off. Add the program in **Linked Games**, then return to **Customize → Local button playback**. Review the directions and choose the program.

- On Windows, macOS and X11, the selected directions stop working on **all mice** while that program has focus. On the dock, choose **Disable for all mice this session**. The wired mouse uses **Enable for this session** for its ordinary button and wheel assignments.
- On [Wayland](#wayland-input-setup), choose **Enable for this session**. Only the selected USB device is affected.

Switch away to scroll normally. Returning to the program resumes the effect. Choose **Stop** or unplug the receiver to end the dock session. Your other assignments stay saved. Wheel tilt can send the same vertical events. Games reading raw input may ignore these changes.

**For thumb buttons and extra actions**, add the program in **Linked Games**. Return to **Customize → Buttons on this mouse**, review your assignments and choose the program. On Windows, **Enable extra actions for this session** keeps the original input. If you assign F to thumb button 1, the program can receive both **1** and **F**. On [Wayland](#wayland-input-setup), **Enable for this session** replaces the selected inputs. macOS and X11 support editing only for these extra actions.

These actions require an explicit start and work only while the chosen program has focus. Your ordinary keyboard stays separate. Reconnecting the USB device requires a new session. Only one manual session runs at a time.

The same option is available on [specific older Naga and Mamba connections](legacy-usb.md#fixed-thumb-buttons-and-wireless-mice). For a Naga with a **123 / Num** switch underneath, select **123** before using the thumb buttons. The Naga 2012 and six-button Naga Hex need Windows for the thumb grid. The Mamba 2012 receiver supports the listed pointer buttons. The Mamba RGB receiver also supports wheel tilt.

#### Macros in games

Check the game's rules before assigning a macro, including one stored on a device. If macros are prohibited, leave them off. UnSynapsed cannot tell you what a game permits.

- **Keyboard Function** maps a button to a key. The key stays down until you release the button. For a simple one-key tap, the desktop macro picker can offer this as a separate choice. Review the replacement before saving. It leaves the macro in your library and removes its timing from that button.
- **Play in UnSynapsed** uses a registered shortcut. On Windows, local playback sends ordinary [Windows input events](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-sendinput) with SendInput. Some applications ignore these events. Windows can also reject input across privilege levels. The optional Controls driver handles input selection on certain accessories. It does not change how Windows receives a macro.
- **Onboard macros** need a device with macro storage. A profile slot alone is insufficient. For example, the Viper V3 Pro can store a keyboard assignment but needs software for a macro. A working media key does not establish that a game accepts software keystrokes.

In **App Shortcuts > Global shortcuts**, choose **Test shortcuts** while an enabled shortcut is registered. Press one of the listed shortcuts to see what UnSynapsed receives. The test pauses global shortcut actions and ends when you choose **Stop test**, leave the page, switch windows or lose the registration. It grants no permissions and sends no input. A successful result confirms delivery to UnSynapsed only. Games can handle the same input differently.

By default, any keyboard can trigger a desktop shortcut. The desktop may reserve a combination before it reaches other applications. The [Wayland USB option](#wayland-shortcut-source) listens only on your selected device and leaves the original key visible. On Windows, try the assigned button on its own first. Holding Shift, Ctrl, Alt or Win changes the registered shortcut Windows looks for.

During normal macro playback, look for a new attempt number beside the shortcut. If the number stays the same, check that the shortcut is enabled and registered. The latest result goes away when you edit the library or exit. A completed playback means UnSynapsed finished its steps. It cannot confirm that the other app acted on them. The app keeps no playback log.

During desktop macro playback, pressing another ordinary macro shortcut stops playback. It does not start a second macro. Choose **Queue** to play compatible shortcuts in order. Windows, macOS, X11 and Wayland desktops with verified focus keep queued playback in the original window. On a Wayland desktop that only provides the shortcut and input portals, playback follows focus. Keep the intended app in front until playback ends. Changing the active shortcut or losing its registration stops the macro and clears pending requests. If too many presses arrive at once, playback stops instead of repeating a burst later. Release the shortcut and press it again to start fresh.

If a game rejects the input, use the game's own binding options. Do not disable game protections or install unofficial drivers.

#### Keypads and accessories

On Windows, start with **Customize > [Check Windows support](#windows-input-support)** above the keypad diagram. The keys and wheel can have different results. Some Tartarus V2 installations filter only the extended keyboard interface. UnSynapsed checks and claims the filter before temporarily switching the keypad to software mode. Stopping playback restores the previous mode. If Windows locks or shows a secure prompt, saved playback can resume when you return to your desktop. If cleanup fails, reconnect the keypad and review the error before choosing **Retry playback**.

**Tartarus Pro and Tartarus V2** · Open **Customize → Local playback → Assign a control…** and choose **Key 01**. Select **Keyboard Function**, choose a key such as **F** and select **Save locally**. Wait for **Local playback · On**. In a text editor, check that Key 01 types just the assigned letter and that the number row on your regular keyboard still works normally.

For a second layer in the same keymap, select **Standard**. Assign a key you can hold, such as **Key 20**, to **Hypershift** and choose **Save locally**. Select **Hypershift** under the diagram, edit another key or thumbstick direction and save it locally. Hold Key 20 to use the second assignment. Unchanged controls keep their Standard actions. If you clear the last active Hypershift assignment in the bank, the modifier key returns to its ordinary action. To switch to a different keymap instead, use **Switch Keymap** on Standard.

While a local keymap bank is playing, the Tartarus V2 can show maps 1–8 on its three indicators. The Tartarus Pro can use its light strip if it reports a reversible live color. Maps 1–8 use red, green, blue, yellow, magenta, cyan, white and off, in that order. A held keymap changes the indicators until you let go. Stopping playback restores the previous lights if the same keypad is still connected and the lights are unchanged. The active map stays visible in the app even when lighting control is off or unavailable.

**Naga Hex V2 and Naga Chroma** · The numbered side pad has its own local layer. You can hold one side button to change what the others do. If you save only a second action, the ordinary press keeps the original number or punctuation. The pad still needs exclusive input access.

**Tartarus V2 Pro** · The local layer covers the thumbstick. In 4-way mode you can hold one axis to shift the other. In 8-way mode each diagonal has its own action, so use **App Shortcuts > Hold Hypershift** or link a mouse to hold the layer.

For local keymaps, use **Customize > Keymap**. The V2 Pro can switch local thumbstick assignments while you hold a direction or cycle through them one map at a time. The other keys keep their device settings. Use the same direction mode for all maps in a bank. Local switches leave stored hardware keymaps alone. On import, a changed bank gets a separate copy so its switches still point to the intended destinations.

To change maps from another device, use **Inter-Device** or **App Shortcuts** and choose the keypad’s **Local playback** action. **Next** and **Previous** stop at the ends of the active bank. Trying to step past an end leaves a temporary map active only until you release its key. **Cycle up** and **Cycle down** wrap around. These shortcuts work while the keypad is running local playback, even if no onboard slots are saved. The V2 Pro also offers separate slot actions for its hardware maps.

**Special keys** · Where the device reports independent presses and releases, you can hold one local special key to change the others on the same device. If the usual action changes DPI or runs a system shortcut, save a supported **Standard** action first. A button that only reports a tap or a wheel turn cannot hold a layer. A single eligible key can follow a shortcut or a linked mouse.

**Use the mouse’s own Hypershift button on another device** · Leave the mouse button assigned to **Hypershift**. If you previously assigned a function key or **Inter-Device** to that button, switch it back first.

1. On the keypad’s active profile, open **Customize**, switch to the **Hypershift** layer and save a second action locally for a key or thumbstick direction. Importing the layer or assigning **Hypershift** to a **Standard** key alone won’t enable **Check**. If playback is paused, choose **Resume playback**. Open **Local playback > Mouse Hypershift**.
2. Choose **Check** for the mouse and connection you’re using. Wait for the press prompt, then press and release the mouse’s Hypershift button within 20 seconds. If you held the button while the check was opening, let go first.
3. Choose **Link Hypershift** once the app detects both events. Keep UnSynapsed running. The link stays on this computer across restarts. Repeat for another keypad, or choose **Unlink Hypershift** to stop following the mouse.

The check is available on select Naga and Basilisk connections. A separate dock or shared accessory must identify a single awake mouse with no other paired device. On a mouse's original receiver, a paired keyboard uses a separate report. If that receiver reports the mouse asleep, wake the mouse and refresh the device list. The result stays on the page while the same devices and profile are active. A failed check leaves the link and mouse unchanged. If the interface opens but no special button reports arrive, check that holding the button actually shifts another assignment on the mouse. Some firmware switches layers internally without reporting the hold to the computer.

**If no special button reports arrive**, choose **Try a direct read**. This experimental check requests the current state of the same private mouse buttons. Leave the button released until the prompt. Then hold it briefly and release it within 20 seconds. Keep the check in the foreground. For a Naga V3 Pro, leave **Ring finger click** assigned to **Hypershift**. Test the cable and the receiver separately.

Choose **Link Hypershift** only after both events are detected. Direct reads run up to 40 times per second during the check and while the link is active, which may reduce battery life. A delayed or invalid response stops the link. Release the button and choose **Retry**. An existing link based on notifications continues to use notifications.

Support depends on the mouse and connection. If the direct read fails or the mouse responds without a change in Hypershift, UnSynapsed cannot verify a shared hold. The check leaves the mouse assignments and mode intact. No keyboard recording or USB capture is needed.

On Linux the button interface can need separate permission even when mouse settings work. If **Check** reports access denied and shows **Linux device permissions**, expand it and review the optional command. It grants apps in the active desktop session access to that model’s button interface, which can also carry keystrokes. Only use it on a trusted computer. Run the command, reconnect the USB device and check again.

Unlinking a mouse leaves the Linux permission in place. It also applies to matching receivers and devices paired to them later. To revoke it, remove the matching `70-unsynapsed-xxxx-hypershift.rules` file from `/etc/udev/rules.d/`, reload udev and reconnect. Leave the normal control rule in place.

If you change connections, including moving to a different USB port on some systems, unlink the old mouse and check again. If a release is lost, the keypad stops following the hold after two minutes. Release and press again to resume.

**Use a shortcut instead** · To shift only the keypad, assign **Inter-Device > your keypad · Hold Hypershift** to a mouse button or set an unmodified function key under **App Shortcuts**. Any device sending that key can trigger it. On Wayland, approve the shortcut when prompted. Both methods require local playback on the keypad.

Keep UnSynapsed running. On Windows the keypad still needs a compatible input filter for local replacement. A saved assignment alone doesn’t confirm that playback is active. Check **Local playback** before testing. After importing a profile, save the assignments you want to enable.

**Tartarus Pro (`0244`)** · Testing switch travel for actuation or controller assignments can suspend normal typing on **all 20 main keys**, even if you selected only one. During playback, switching away from the game stops the assigned output but can leave the keypad in travel mode. Choose **Stop** in **Local key playback** or **Stop test** in the controller tester. If the app closed unexpectedly or the keys still do not type normally, unplug the keypad and reconnect it. This [whole-keypad mode](https://github.com/openrazer/openrazer/issues/2916) is separate from ordinary key assignments.

For a **Tartarus Pro** bank that uses switch travel, open **Customize > Local playback** to review the keys, curves and actuation points in each map. Use **Test inputs**, run the replacement test and confirm that normal actions stopped before enabling the bank. All pressure-sensitive inputs are required. Wait for the keys to be fully released before testing. The main grid uses position reports. The thumb button, wheel and directional pad still need their regular input support. Changing maps clears the previous axes. Release and press again to use an axis on the new map. This bank runs until you stop playback, change its assignments, disconnect the device or exit the app. The game-specific travel test uses just the selected profile.

If Linux reported “This is not a separate keypad switch interface,” the assignment is already saved. A media control on the keypad can report the same arrow codes as its thumbstick. The app now checks for the keypad’s physical keys to distinguish the two. Close any other remapper using the keypad, release its controls and choose **Retry playback** if it remains inactive.

**Thumbsticks** · 4-way can press two cardinal directions together. 8-way gives each diagonal its own action. Selecting a direction replaces the whole stick. Default directions use navigation keys. Uncheck a direction to leave it inactive. On a supported analog keypad, local playback temporarily uses digital output. **Read device mode → Change device mode** is a separate explicit change to the device-wide report mode and the runtime mapping in profile 1. Choose **Analog** there to return to joystick output.

When you import a partly mapped Tartarus stick, the preview shows the output for each direction on Standard and Hypershift. **Keyboard navigation** keeps the local defaults, including Page Up for up-right. Choose **Joystick** to fill only the missing directions with joystick axes. This option is available for eight directions on all three models and four directions on the V2 Pro. Unassigned Hypershift directions follow Standard. The preview lists the required output backend. Cancel to keep your library unchanged.

On a compatible Tartarus, choose **Set up WASD… → Save WASD locally** in local playback. This replaces the four Standard directions in the selected profile and keeps your separate 8-way assignments. Hold up-right for W+D, then move to up to release D while keeping W held.

#### Horizontal scrolling

If the mouse accepts Scroll left or Scroll right but a wide document still won’t scroll sideways, choose a method based on where you want it to work.

- **Across apps** · Read the button on the active mouse. Choose **Mouse Function → Scroll left (local)** or **Scroll right (local)**. Review the suggested function key and choose **Save**. On a Naga Pro, UnSynapsed waits for the mouse to confirm that key before adding a new shortcut. Each press sends one horizontal step while UnSynapsed is running. Any keyboard can also trigger the shortcut while this mouse is connected. When UnSynapsed is closed, the button sends the function key. On Wayland, approve the shortcut and pointer access first.
- **In one app** · If UnSynapsed cannot distinguish Standard and HyperShift, leave the mouse assignments intact. With the wheel still scrolling vertically, open a clean profile using **Preview without switching**. Assign **Wheel up → Scroll left** and **Wheel down → Scroll right** using the options without “(local)”. Choose **Save locally** for each. In [Linked Games](#linked-games), select the app’s executable and choose the profile under **Local profiles**. Leave the onboard slot set to **None**. Review both wheel mappings and enable the link. On Wayland this uses the selected Razer mouse. On other desktops, all mice can trigger the mapping while that app has focus.

If a save fails, read the button again before retrying. A timeout can leave a function key on the mouse even if the shortcut could not be added. Check **App Shortcuts** for existing shortcuts before reassigning the button.

#### Other buttons and controls

**Pro Type Ergo** · With **Multimedia Keys** first, press **Fn** and the key to send F1–F12. With **Function Keys** first, press it alone. Linked Games uses the F-key assignments in the selected row when the computer receives those keys. No second Hypershift key is needed. Media controls stay with the keyboard. Check the mapping review for which keyboards will be affected.

**Pro Type Ultra** · Try **Fn + Esc** first. On supported firmware this switches the physical row. Match **Customize > Function Key Primary** to the row you want to edit. For a keyboard still sending F-keys, Windows and Linux offer **Multimedia Keys > Enable multimedia shortcuts** over USB or the awake keyboard’s original receiver. Unmodified F1–F10 on all keyboards then control mute, volume down, volume up, mail, refresh, previous track, play/pause, next track, calculator and the file manager while UnSynapsed runs. The desktop decides how to handle each command. Fn and both brightness keys stay with the keyboard. Keep this option off if the physical row already sends media commands. Enable only one software row at a time.

**Blade function row** · In **Customize > Function Key Primary**, recent Blades can switch the row in hardware. On older models with a software row, choosing **Multimedia Keys** on a connected laptop registers unmodified F1–F11 across keyboards on Windows or Linux while UnSynapsed runs. Use **Enable multimedia shortcuts** for an existing or imported selection. Use **Pause multimedia shortcuts** to stop or choose **Function Keys** to return to normal. Only the local choice authorizes shortcuts.

F1–F3 control mute and volume. F4 sends Super+P for projection. F5–F7 control playback. F8 and F9 adjust the laptop display if the OS supports it. F10 and F11 adjust keyboard brightness when lighting management is enabled. Fn, F12 and modified combinations such as Alt+F4 keep their usual behavior. The software option cannot invert the physical Fn layer. Existing shortcuts take priority. Linked input sessions can temporarily take over. On Wayland, approve the shortcuts and playback in the desktop portals.

If Windows denies access to display brightness, check the built-in display’s brightness slider in **Windows Settings > System > Display**. For keyboard brightness, check which app controls the keyboard under **Settings > Lighting**. UnSynapsed leaves the keyboard alone while [Windows Dynamic Lighting](#windows-dynamic-lighting) controls it.

**Mouse Button 6** · On macOS and Linux, choose **Mouse Function → Mouse Button 6 (local)** on a compatible button and review the proposed trigger. Keep UnSynapsed running. The trigger key and its modifier combinations are reserved across keyboards. macOS needs Accessibility and Input Monitoring. X11 reports button 10. On Wayland, the desktop portal must approve the free function key and all 15 modifier combinations. The optional [USB shortcut source](#wayland-shortcut-source) leaves modifiers alone and listens for the physical function key on the selected device. Both send the Linux Forward button. Games that only accept physical mouse input may ignore the click.

For a Windows or Linux shortcut with the Windows key, capture the other keys first and click **+ Super (Win)**. Capturing a new shortcut replaces the previous combination.

The cooling pad supports short presses. Connect the Wireless Control Pod through your operating system and use **Scan paired Bluetooth**. In Command mode, the Pod switches all gestures together and keeps the default mute and media actions for untouched controls.

**Source on the Wireless Control Pod** can change the desktop’s default playback device. For an unassigned single click, choose **Customize → Review Source click**. The [Pod’s default mapping](https://apps.razer.com/synapse/products/1382/mw/main.1cdbf022a042442adf43.js) suggests **Audio Function → Switch playback device → Cycle down**. Review the next connected output, choose **Use audio function**, save the assignment and enable local playback. You can also choose Cycle up or Toggle. Assign double-click separately.

The output list is checked again on each press. Opening the editor, starting the app and leaving Source unassigned keep the current output. Windows communications settings stay separate. In the Pod’s **Audio mode**, Source controls a linked speaker’s physical input instead.

Playback and testing can temporarily switch a whole device into software mode and pause other onboard assignments. Stop playback or cancel the test to restore the previous mode. If restoration cannot be verified, reconnect the device before trying again.

- **Windows** uses standard device access for most controls. Replacing the original action on some keyboard wheels, gaming keypads and mouse number pads needs a device filter. See [Windows input support](#windows-input-support).
- **Linux** needs device access and permission to use `/dev/uinput` for output. Dedicated wheel and keypad inputs also need exclusive access to the corresponding `/dev/input/event*` nodes.
- **macOS** requires separate USB interfaces for wheel or keypad interception. Allow Input Monitoring and Accessibility if prompted.

### Stop a local macro with another key

On the Tartarus V2 Pro, open **Customize > Macro & Keystroke Interruption**. Choose **Any** to interrupt with any eligible key or select up to four dedicated keys. During local playback a fresh press stops the other running macros for that keypad and releases held dynamic keystrokes. Release an interrupted key before pressing it again. If your operating system combines keyboards, the same key on another keyboard can also stop a local macro.

This option requires UnSynapsed to be running. It leaves onboard macros alone. Keyboards with hardware interruption tables still use their own device settings.

### Two actions on one analog key

1. Connect a supported analog keyboard or keypad by USB. In **Customize**, select an ordinary key on the standard layer. Open **Dynamic Keystroke > Dual-step actuation**. On keys that only offer the second editor, choose **Dual-step actuation** directly.
2. Choose a keyboard shortcut, controller button or joystick button for each stage. Set a deeper press point for the second action. Each action stays held until the key travels back above its own release point.
3. Drag **Preview** to check both actions without sending input. Choose **Save locally**. Under **Local key playback**, choose a game and test the switches. For a Tartarus Pro bank, use the [keypad playback test](#keypad-keymaps) instead.

Keep UnSynapsed running. The device keeps its normal mapping outside the session. Import previews list both actions and their distances. If either action needs an unsupported output, the importer skips the pair. The two actions travel together in a local profile backup. Writing one switch setting to an older keyboard still stops if that would replace an independent second stage.

### Controller input on analog keyboards and keypads

Connect by USB for live switch travel. In **Customize**, use the controller diagram to assign a stick direction, trigger or button to an eligible key. Choose a game under **Local key playback** and leave UnSynapsed running for these local assignments.

For local output on Windows, **Controller** needs an existing ViGEmBus driver and **Joystick** needs a free vJoy device with the selected axes and buttons. Linux needs write access to `/dev/uinput`. macOS requires permission to create virtual HID devices. UnSynapsed does not install drivers.

On a Tartarus V2 Pro, **Onboard controller** assigns a single controller action to a key on the selected layer. Save locally, then use **Onboard profiles** to review the slot and its active keymap before writing. For a custom response curve or simultaneous keyboard output, use **Controller** and local playback.

Where available, **Gamepad Override** mutes the original keys mapped to controller inputs. Turn it off to keep typing with those keys. New Tartarus V2 Pro profiles start with both outputs enabled. Existing profiles keep their setting.

Turning off **Keyboard Input Passthrough** also mutes other ordinary keys. Check the list under **Local key playback** first. These changes apply while the game has focus. Wayland limits them to the selected device. On Windows, macOS and X11, the same keys on other keyboards can also be muted.

### Switch presets

On keyboards and keypads with per-key Rapid Trigger, go to **Actuation**. Read the switches when connected, select the keys you want to change and expand **Switch presets**. Pick a built-in preset or a saved profile with switch settings. The preview groups keys with the same values. **Apply to selected keys** changes only the values in the preview. Your assignments stay in place, including when you choose **Analog WASD** or **Racing**. A saved profile can supply settings for just some of the selected keys.

Continuous Rapid Trigger applies across the profile. It appears in the preview only when the selection and preset cover the whole switch table. The Tartarus V2 Pro uses the current keymap for its defaults. Special-edition presets require a matching keyboard read. **Reset actuation** remains a separate shortcut for a uniform distance with Rapid Trigger off.

### Gaming Mode combinations and Dual-Keypress Priority

**On keyboard** indicates a device setting. On models with the Windows hardware preset, Windows and Menu are included. Alt+Tab and Alt+F4 use separate flags, including on compact keyboards. Alt+Space uses a device flag only on models with the extended table. Other shortcut options marked **Local** need a running session. Review which keyboards it covers before you start.

Fn+U or Fn+Z can send Sleep, depending on the keyboard. Local blocking acts on the Sleep command and includes dedicated Sleep keys within the selected scope. It leaves ordinary U and Z alone. On Windows the Copilot option matches Win+Shift+F23, including the same combination typed manually. The Xbox key has no independent Gaming Mode switch.

On the Huntsman V3 Tenkeyless 8KHz (`02E5`) and Huntsman V3 Pro Low-Profile Tenkeyless 8KHz (`02E6`), select onboard slot 1 and choose **Read switches**. Under **Customize**, choose up to three shortcuts for Gaming Mode to block. Under **Actuation**, choose **Dual-Keypress Priority** to edit the priority keys. The app verifies changes on the active keyboard and keeps the choices in the local profile. Saving an onboard profile excludes those two controls, even for slot 1. The review lists each exclusion.

### Snap Tap

On supported keyboards, look for **Snap Tap** in **Customize** or **Actuation**. Last input priority gives the second key priority while both keys are held. Release it to resume the first. A and D are the default pair. You can change the keys. Depending on the device and connection, the editor accepts one pair or up to four. If the panel asks for a game, choose one under **Local key playback** and keep UnSynapsed running.

Check the game’s input rules before enabling key priorities or shortcuts. Software Snap Tap requires local playback while the linked game has focus. On Linux, use local X11 or follow [Wayland input setup](#wayland-input-setup). If you select **Apply only when Gaming Mode is active**, Gaming Mode must also be on.

On keyboards that support the Gaming Mode condition for onboard Snap Tap, choose **Read switches**, then enable and save Snap Tap. Turn on **Apply only when Gaming Mode is active** and review the warning before choosing **Start**. **This changes the onboard profile.** Turn the condition off to stop the session before switching devices or profiles. A profile change, disconnection or unexpected exit can leave Snap Tap off.

If restoration fails, return to the original keyboard and onboard profile. Choose **Read switches**, then **Restore Snap Tap** if offered. If the app cannot verify the original settings, check the key pairs and enabled state manually.

### Windows input support

Synapse can stay closed. Import and back up anything you want to keep before uninstalling it. Onboard profiles, stored macros and ordinary device settings work independently of the optional input filter.

On Windows, select the device and open **Customize**. Choose **Check Windows support** in the **Local playback** row above the device diagram. You can run it before saving an assignment or while playback is active. If the button is disabled, connect the device by USB or its original receiver and wait for any pending operation to finish.

The check reads driver information without opening the controls or changing the device. A keypad can report separate results for **Keypad and thumbstick** and **Wheel**. To test a saved replacement, expand **Local playback** below the diagram. If automatic playback is on, choose **Stop playback** first. Choose **Test inputs**, select the controls and choose **Test replacement**.

The assignment editor shows the last Windows check for that control. **Local playback** keeps the results for the current connection alongside the actual playback status. A filter can be present even if playback failed. Recheck after reconnecting.

Keyboard wheels, Tartarus V2 and Pro controls, and the side numbers on Naga Hex V2 and Naga Chroma need a filter to suppress their original Windows actions. **UnSynapsed Controls** is a development driver. There is no signed driver download. The app does not install drivers.

If **Check Windows support** detects a compatible Razer filter, Synapse can stay closed. If only the keys and thumbstick pass, test them without a wheel assignment. Removing the filter can stop those remaps from working. **No compatible filter found** means the assignment that needs that filter stays saved but inactive. **Keep original actions too**, where offered, lets the native action run alongside the new one.

On keyboards such as the BlackWidow Elite, the wheel turns and center click use separate inputs. Turning the wheel needs a filter for replacement. The center click and three media buttons can use the keyboard’s private key reports when UnSynapsed can also check for duplicate media actions. For example, the **Microphone** preset can still toggle mute on a click when both mic volume directions are unavailable.

Expand **Local playback · Some controls inactive** to see which assignments started and why others stayed inactive. Software mode for special keys can make the volume wheel scroll. Choose **Stop playback** to release the controls or **Retry playback** to check the saved assignments again. An ambiguous device, failed mode change or unexpected original media action stops the session.

**Tartarus V2 or Pro without a filter** · For ordinary keys, save a profile without switch travel settings. In [Linked Games](#linked-games), choose the program and select the keypad profile under **Local profiles**. Review the assignments and skipped controls before enabling the link. While that program has focus, mapping **Key 01** to **F** also turns the regular keyboard’s **1** into **F**. The wheel, thumbstick, modifier keys and Caps Lock are unavailable through this option. Some games ignore software input.

Locking Windows or switching desktops stops playback. Release the controls and repeat the test after returning to your desktop. If the app shuts down unexpectedly while the wheel is in software mode, reconnect the keyboard to restore its usual wheel behavior.

### Headset stand automations

Open **Automations** on a supported stand. Choose actions for lifting the headset or putting it back. On the Base Station V3 Chroma, choose **Chroma → Quick Effects → Starlight** to set two colors, speed and brightness separately for each event. The sensor and local rules run while UnSynapsed is open. Game pause sends Esc only when the linked game is in front.

Synapse 4 profiles for the Base Station V3 can list sensor events twice, under automations and as button mappings. Import combines matching references on each side. Check the preview for disabled, incomplete, conflicting or unsupported actions. Ordinary brightness settings import independently.

For an imported profile, open **Automations → Imported actions → Review**. Choose the local scene, playback or recording device, game, macro or global shortcut again. Import macros separately if needed. Quick effects can retain their colors, wave direction and profile brightness. Check their timing and choose whether other devices should follow. **Save** adds a disabled rule. Enable it separately after review. Existing local rules take precedence. Portable backups omit the suggestions and the stand’s local permissions.

Individual profile files can carry these suggestions. They cannot grant permission to run the stand’s local actions, even when the same computer previously approved another profile.

On Wayland, pause, text and one-shot macros require [focus detection](#wayland-input-setup). After saving the rule and connecting the stand, choose **Use desktop portals** to request input control or **Use /dev/uinput** for [local virtual input](#wayland-shortcut-source). This grant applies only to the reviewed stand rules. Changing the profile, disconnecting the stand, locking the desktop or leaving the session ends the grant. Use **Stop playback** to revoke it. Audio and lighting rules work separately.

### Controller and headset controls

- On supported analog keypads, save **Stick Assignment** and **Orientation** locally, then review the destination in **Onboard profiles**. If the device uses different active and stored keymaps, the review asks before temporarily changing the storage target. **Switch Dead-Zone** selects a supported response preset.
- **Thumbsticks** includes deadzones, sensitivity clutch, circular mode and double-deadzone prevention on supported controllers. Under **Triggers**, each side has its own analog range or digital actuation point and Rapid Trigger option. The two analog handles cannot cross.
- Select an available headset button or roller on the diagram for the functions offered by that device. Check **Sound** for single, double or long press settings and **OLED** for supported control knobs. Enable a dial mode before making it active. Keep at least the active mode enabled.

### Switching profiles with both apps closed

On the Naga V3 Pro, open the memory chip beside the profile selector or choose **… > Device options > Onboard profiles**. Save each mouse profile to a different slot.

1. Choose a local profile and a destination. Slot 1 is the default slot. The mouse calls it **Default** and UnSynapsed remembers its local name.
2. To use the same switches in both directions, enable **Profile Cycle up** for the rear top and underside buttons in each profile. This also updates those assignments in the local copies.
3. Choose **Review**. Check the occupied slots and any macros to upload, then choose **Save to mouse**. Keep the mouse awake until verification finishes. Existing macros stay in place.
4. Repeat for the other profile. Press either assigned button to cycle. The mouse handles this in standalone mode, even after you exit both apps.

The mouse stores DPI stages, wheel settings, assigned buttons, supported macros and built-in mouse lighting. A compatible receiver can also store a polling rate per slot. Dock settings, power thresholds and calibration are separate. Live lighting and application-based polling rules require UnSynapsed to be running.

Choose **On mouse** to edit the active onboard slot, including one created in Synapse. Button, wheel and DPI changes are saved to that slot. Switching with the physical profile button reloads its settings and bindings.

The profile menu shows **Active** or a slot number beside a linked name. Select the name to switch to that slot. Use **Preview without switching** to keep edits on this computer. Use **Onboard profiles** to review a full profile write.

Choose a local profile in the device menu or the [tray](#opening-the-app-and-using-the-tray) to activate compatible live mouse buttons and DPI. UnSynapsed checks both **Standard** and **Hypershift**, including the attached side plate. The mouse keeps its stored profiles and DPI stages. If the dedicated mouse editor needs a new onboard macro, it asks before uploading. Cancel to leave the active profile unchanged.

## Importing and recovering local data

UnSynapsed reads dropped exports, Synapse profiles and named macros in the background. Manual imports and first-launch setup both show a preview. Check the selected items and warnings. If you change the selection, choose **Update preview** when prompted. **Import** saves the reviewed changes to your local library. You can cancel the read or preview without changing the library. Importing leaves device settings unchanged.

When a Synapse mouse or gamepad profile enables keyboard Turbo and omits its repeat speed, the preview identifies the button and uses seven presses per second on supported assignments. Check the warning before importing. An invalid speed can cause the button or profile to be skipped.

Synapse can remember different active profiles for two copies of the same device. If the installed database contains conflicting choices, multiple accounts with active profiles for one model, or a missing active profile, the preview flags the model. Both editors keep the existing selection or start with their usual default. Check the selected profile after import. The importer does not save device serial numbers or enable playback.

The preview lists PWM fan names that have no usable plan. You can keep those labels and set the mode or speed later. A cooling pad profile can keep its valid curves even when a fixed preset has no speed. The preset then shows a dash in **Performance**. **Use default** fills the displayed speed in the local profile. Read the pad and review the saved target before applying it. Importing never starts a fan session.

If a profile makes your library unreadable, choose **Review recovery** at startup or in **Profiles**. Check the readable entries, skipped profiles and unresolved macro calls. Recovery preserves unresolved calls as inactive rows and skips profiles that depend on them. Relink each affected row before playback. Review the target sequence before selecting it again.

**Keep library read-only** leaves everything in place. **Back up and restore** writes and verifies a complete copy named `library-before-recovery-*.json` beside the original before replacing the library with readable entries. For incomplete JSON, restore your own known-good backup. Keep backups private.

The library, button labels, desktop settings and Wi-Fi light list use separate writer locks. An empty file ending in `.lock` can remain after shutdown. Only a running writer holds the lock. If another instance changed a file, reopen the app before saving. Desktop settings retain compatible fields added by newer builds and reject unknown schema versions.

### Portable backup (beta)

**Keep the original workspace.** The backup contains a portable subset of one workspace. Review the items it can restore before writing any files.

1. Open **Settings > Profiles > Portable backup** and choose **Review export**. The review captures this workspace’s saved profiles, macros, quick lighting scenes and Studio timelines. If you make more edits, start a new review to include them.
2. Check **Skipped**. The app counts skipped assignments and settings separately from entire profiles and macros.
3. Choose an existing private local folder and select **Export**. UnSynapsed verifies the file before saving it as `UnSynapsed Backup.unsynapsed-backup`. It adds a number if that name is taken. The file is unencrypted and can contain names and recorded keystrokes.
4. Choose **Preview restore**, select a local `.unsynapsed-backup` file up to 16 MiB and click **Preview**. This checks the file and compares names with the current workspace. Previewing leaves your files, settings and devices unchanged.
5. To create a separate workspace, choose **Restore to a new folder**, select a private destination and click **Restore**. The app creates a new `UnSynapsed Restore-…` folder with verified `library.json` and `desktop.json` files. It keeps the current workspace open. The new files are unencrypted.
6. To restore into the current workspace, choose **Review merge** instead. Check which names and keypad banks will change. **Add to this workspace** keeps existing settings and approvals, reuses identical copies and numbers conflicting names. It avoids old links to missing items. Restoring the same data again leaves existing copies in place.

Before merging, the app saves the original local files together in a `workspace-before-restore-…` folder beside the library. Keep that folder private. It can contain device-specific settings, access tokens and permissions. Share only the filtered portable archive with someone you trust. If a merge is interrupted, reopen the app to finish the checked save.

The preview lists duplicate names, unknown models, unsupported connections and missing macro references. Profiles on different models can share a name. A matching name in your library cannot replace a missing macro in a backup.

Conflicting keypad numbers are left unassigned so both mappings can survive. If a map is skipped, the preview counts any switch that would lose its target or lead to a different map as an omitted assignment. A bank with at least two remaining maps keeps the switches whose destinations stay the same.

The archive leaves out device slots, pairing credentials, app permissions, game links, automatic playback, launch approvals and screen captures. Macros that type text, open an app or website, run commands, or switch profiles or lighting are skipped, along with dependent calls and assignments. Supported macros keep their events, timing, loops and folders.

## Managing local profiles

Renaming or removing a profile saves the library and its links together. A rename keeps the stored slot identity. Removal disconnects the profile’s named links and approvals. A direct slot link stays attached to the device bank. Review changed input mappings again before using them.

If a save is interrupted, reopen UnSynapsed. The app checks the saved files before finishing the change. If another editor also changed the files, automatic links stay paused. Choose **Settings > Profiles > Review interrupted save**. **Repair profile links** saves a private copy beside the library and disconnects links to the listed profiles. Reopen UnSynapsed and review those links. Keep the recovery copy private because it contains local settings and permissions.

**Settings → Profiles** lists connected devices with profile controls and devices with saved profiles, even when unplugged. **Load** opens a profile in its editor. For a linked slot, **Switch** requests activation. Where available, **Preview** opens the local copy without switching. **Remove** deletes the local profile and its assignments. The macro library, profiles on other devices and onboard settings stay intact.

If you store a profile in more than one slot, choosing it by name keeps the verified active copy when possible. The tray, shortcuts, macro switches and Linked Games show each linked slot separately. A command saved for slot 4 still selects slot 4 when slot 1 has the same name. If the slot identity changes, review the command and select the new target.

On reconnect, UnSynapsed checks the remembered device and slot again, including when two copies have the same name. Replacing the device, changing the active slot during a pending switch or choosing a different profile cancels the old request. Controllers that read their active bank from firmware keep that choice at startup.

When you rename a profile used in a macro, review the affected switches and any macros that call them. **Rename** updates only switches whose saved slot still matches. **Cancel** leaves the library unchanged. Review and save affected macro shortcuts again before using them. For any missing or replaced slot, reopen the macro and choose the correct target.

If you remove the profile open in the dedicated mouse or dock editor, that editor returns to the last device read. Cancel the removal and save a copy first to keep unsaved changes. Choosing **Remove and discard edits** clears the unsaved changes as well. The last removal clears the saved group. A catalog editor may show a temporary **Default** until you save a new profile.

## Lighting at startup

1. Save a timeline in **Chroma Studio > Studio**. If you switch away from an unnamed timeline, you can name it in the save prompt.
2. Choose the device and profile you want to use. Open its **Lighting** page and select **Advanced Effects** where available. Pick a compatible timeline and choose **Play** to try it. Playback runs in UnSynapsed and leaves the device’s stored effect intact.
3. Check **Play on … when UnSynapsed opens** for each device you want to start automatically. You can also change this setting in **Settings > Lighting > Startup lighting** with the saved timeline selected. For playback after signing in, enable **Settings > General > Start UnSynapsed when I sign in**.

UnSynapsed checks the device, connection, profile and active slot before starting. It skips playback if the device is busy with a game, a lighting rule or another effect. **Stop** ends playback for this session. Clear the checkbox to cancel future starts. You can clear it in **Settings > Lighting > Startup lighting** even with the device unplugged.

If Studio reports that **Custom Frame** is active after a restart, close any other RGB apps and choose **Check lighting again**. The device can keep that mode after interrupted playback. UnSynapsed cannot tell who started it. If you know playback was interrupted and no other controller is using the device, choose **Reset Lighting** next to the message or on that device’s row under **Settings > Lighting > Devices**. Confirm the native Static effect, check brightness and start the scene manually. Reset is available only on supported devices. Your saved timeline and startup choice stay intact.

For the USB Chroma Addressable RGB Controller, **Lighting > Quick Effects** also offers **Play on … when UnSynapsed opens**. This starts the approved local profile's saved per-port effects after checking the connected LED layout, without opening the device page. It replaces any startup Studio timeline for that controller. **Stop live effect** stops playback for the current session. Clear the checkbox to prevent playback on future launches.

Start **Audio Meter**, **Reactive** and timelines with key toggles or button triggers manually. Startup playback never opens an audio or key listener or shares your screen.

## Linked Games

Use a different set of buttons in each program, even if your device has no free onboard slots.

Open **Linked Games** in a device’s profile menu to see the games that use that profile. Each game counts once, even if it uses both assignments and lighting. A named onboard slot also counts. Removed games appear separately with their links paused. A direct slot, a Studio scene or an audio preset on its own has no link to a named profile.

Replacing a stored slot can give it a new identity, even with the same name and number. Once that change is known, the old link stops switching profiles and no longer prevents UnSynapsed from remembering a physical selection. Open **All games** and edit the game to choose the replacement. A manual switch also takes priority over games already open.

Use **Link Games** to add the profile to a new or existing program, then review and save. The list shows each program’s other devices, sound presets and timing too. **Remove link** removes just that entry. Changing a local input mapping requires a new review. **All games** clears the profile filter.

**All games and programs** automatically includes read-only discoveries from local storefront installations. The first time you open Linked Games, the app scans in the background. It refreshes about every two minutes while the page is open. Use **Refresh installed games** for an immediate rescan, and **Discovered games** to filter by storefront. **Unlinked games** also includes discoveries. Installing or uninstalling a game updates only the discovery list. The app keeps saved links and removed games. Selecting a discovered tile opens the existing editor to review its executable and save the desired links. Scanning never starts a game, switches profiles or enables input playback.

Open **Linked Games > Devices** and select a device card to browse its profiles. Choose a profile at the top. Use a game’s checkbox to add or remove that assignment. A dash means a different profile is linked. For a newly discovered game, check the executable and the suggested link before saving. Select the game image to edit its other links.

Use **Games** or **Programs** to filter the gallery. You can change the category in the editor without affecting activation or input approval. Device icons show which devices are linked, even while disconnected. The **Unavailable** view and darkened covers identify saved executable paths confirmed missing by a background check. Name-only links and paths that cannot be checked remain unknown. Refresh checks availability again without changing the saved executable, cover or profiles. In the full game editor, **Remove link** pauses the entire game and hides it from the gallery. Restore it from **Removed games**. Removed discovery suggestions stay hidden across refreshes and application restarts.

The gallery uses available local covers (including Steam library art and Linux launcher covers), then a local Steam icon when available, otherwise the generic game symbol. It decodes only visible thumbnails in the background and caches them for the current session. An explicitly saved cover still uses the existing persistent cover library. Discovery does not download images, access storefront accounts or send the installed-game list anywhere.

Automatic discovery supports Steam on all three platforms, Epic Games on Windows and macOS, GOG and Riot Games installation records on Windows, Lutris and Faugus Launcher on Linux, and Windows registered games that have a local MicrosoftGame.config declaration. General Windows apps remain available through the explicit picker. Riot discovery reads local product metadata and client installation records for VALORANT, League of Legends and Legends of Runeterra when their game executable exists. Shared client, Vanguard and helper processes are excluded. TFT shares the League executable. Other launchers can be added manually.

**Scan for games** keeps separate choices for programs installed in the same folder. Filter by title, folder, executable or Steam app ID. Hover over a result to see its path. A Steam entry opens its installation folder so you can choose the file that stays open while playing. Selecting a result does not save or enable a link.

On Windows the scan checks Steam, Epic Games, GOG, Riot Games and locally installed apps registered to your Windows user. For a [packaged app](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/package-identity-overview), hover over its entry to see the app ID, package version and path. A shared launcher or an uncertain target opens a folder for review. If a folder cannot be opened, select **Running programs** while the game is running and choose its own executable.

After a Store update, edit the existing link and scan again. A matching app ID in another package version appears first with **Different version**. Choose the new game file, save the edit, then review and enable any local mappings again. Only the exact program path activates a packaged link. A title, launcher or matching app ID cannot move it automatically.

On macOS, choosing an application bundle uses its declared [main executable](https://developer.apple.com/documentation/bundleresources/information-property-list/cfbundleexecutable) under `Contents/MacOS`. This keeps a helper in the same folder from becoming the target. If the declaration is missing, ambiguous or points outside the bundle, choose the executable itself. For a launcher that starts a different application, choose the running game instead.

On Linux, **Scan for games** checks Steam, Lutris and Faugus Launcher, including native and Flatpak installations. For Wine or Proton, select the game’s `.exe`. Matching requires a single identifiable game executable.

**Wayland** · On Sway, Hyprland and niri, **While focused** can switch onboard profiles, audio and lighting. niri 26.04 reports focus without a fullscreen flag, so use focus rules instead of automatic fullscreen detection there. On GNOME Shell and KDE Plasma, enable the [optional focus helper](../integrations/wayland/README.md) for the same behavior. For KDE, export the helper, open **System Settings > KWin Scripts > Install from File** and select *UnSynapsed-Focus.kwinscript*. Enable **UnSynapsed Focus** and apply the change.

UnSynapsed uses the compositor’s local connection to identify the focused process. If that connection is unavailable, the desktop reports no usable process ID, or you use another Wayland compositor, choose **While running** to switch on launch and restore on exit. A link for local input still needs a verified foreground window.

1. Save a local profile for each program. Choose **Preview without switching** in the device profile menu to edit assignments locally.
2. In **Linked Games**, add or edit a program. Use **Browse** to open the system file picker, including other drives, or choose the executable under **Running programs**. Select the program that owns the game window.
3. Under **Local profiles**, choose a saved or imported profile for each device. For a keyboard and keypad together, use **Add keyboard or keypad** after choosing the first profile. You can also link one mouse and use its active DPI on supported models. Leave the onboard slot set to **None** for each of these devices.
4. Under **Lighting**, choose a saved profile or Studio scene for each device. You can link lighting on its own, including on supported docks. A new input selection suggests its matching profile lighting when available. Choose **None** to leave that device’s lighting alone. Existing links keep their lighting choices.
5. Save the link. Under **Local input profiles**, review the mappings and skipped inputs by device. A keyboard shortcut that cannot be identified independently can be skipped while the mouse mappings remain available. Choose **Enable automatically** for one link or enable all available links. For a temporary test, check **This session only** before enabling.

Alt+Tab or click another window to switch. An unlinked window gets your normal inputs. On X11, switching can pause when the window manager and keyboard focus point to different apps. Click inside the intended window to restore focus. Automatic links resume when UnSynapsed starts, including in the tray. **Pause local profile switching** pauses linked input profiles and local profile shortcuts across restarts. **Disable** forgets an individual approval and keeps its program link.

To end a manual session, choose **Stop** on the device page. To pause automatic playback for that device, choose **Stop playback**.

#### Switch a local profile with a shortcut

1. Add the exact application file in **Linked Games**. Leave automatic input switching off if you only want a shortcut. Connect the target device. On a Naga V3 Pro, open **Customize** to read the current button assignments.
2. Open **App Shortcuts → Global shortcuts → Add shortcut → Local profile**. You can also choose **Local profile** under **Switch Device Profile** in a desktop macro, or in a supported button’s profile or inter-device picker.
3. Choose the target profile and program. Check the full executable path, controls and skipped assignments. Choose **Use profile** and save the shortcut or macro. A macro needs an enabled desktop trigger. Choose a trigger outside the profile’s input and output keys.
4. Press the shortcut in that window. The selected software rules replace the current local input mappings until focus changes. Press another shortcut to switch again. Returning to the window requires another press. An existing automatic link can resume on its own.

The device can differ from the one that sent the shortcut. UnSynapsed checks the physical source, saved rules, nested macro steps and program at activation. Review again after changes. The switch leaves your selected editor profile, onboard slots, button banks, DPI and saved game approvals alone. Use **Linked Games** for temporary side buttons, M-key mode or DPI. An optional lighting scene plays separately after activation. Wayland requires a verified foreground window.

Macro JSON and local profile files keep the target profile and scene names as suggestions. After import, select the program, review the controls and choose the scene again. Exporting leaves the original shortcut unchanged.

Renaming or removing the target profile opens a review of affected shortcuts and macro steps. Confirming the change removes direct local profile shortcuts and leaves those macro steps inactive until you review them again. Check any buttons that send the former shortcut keys. A newly created numbered device library also needs fresh approval for local macro switches.

#### Check device links

If one device’s lighting is unavailable, open the link and choose **Check lighting again** beside the device. After a successful manual lighting preview, UnSynapsed also retries a failed check when it next needs the device. Verify the profile or scene selected under **Lighting**. **None** leaves that device alone.

Each keyboard or keypad can have its own Hypershift layer. A key emitted by several devices can have only one mapping in the combined plan. If a keypad and mouse both send **1**, choose which profile should remap it. The link checks every selected connection before starting. Identical devices with separate numbered libraries need their own reviews. Only one library can control shared desktop keys at a time.

Existing links need one initial review. UnSynapsed remembers a fingerprint of the program path, physical connections, receiver slots, mappings and macro actions. Changing a connection, assignment or assigned macro requires a new review. The same connection can resume after a replug. A replacement at the same port or receiver slot may be indistinguishable from the original device. Local links never upload macros, enable analogue sensors or save slots. Temporary DPI uses the live setting and restores the previous value if the slot and DPI still match.

Supported numbered side buttons use the mouse’s live assignments while the program has focus. For example, mapping side button 2 to 4 leaves the keyboard’s 2 key alone. On focus loss, UnSynapsed restores the previous assignments if the plate, slot and live values still match.

Other software mappings use standard input events. On Windows, macOS and X11, the same key on another keyboard or mouse can also trigger them. A button already playing a firmware macro may have no distinct input to remap. Some games read raw input and bypass local mappings.

**Older BlackWidow keyboards** · Save key assignments in **Customize**, link the keyboard profile to a program and keep UnSynapsed running. The full-size `011A` and `011B` models also have M1–M5. On systems that need it, UnSynapsed temporarily switches the keyboard to a mode that sends F13–F17 while the linked window has focus. Fn shortcuts may change during that time. The `011C` Tournament Edition has no macro column. App Shortcuts avoids suggesting F13–F17 when a full-size board is connected, selected or has saved M-key assignments. If an existing shortcut uses one of those keys, choose a free key under **App Shortcuts** and update any bindings that use the old shortcut.

On Linux, if `hid-razer` already exposes the M keys, UnSynapsed needs read access to the keyboard’s input event node. Otherwise, the optional [BlackWidow rule](../devices/72-unsynapsed-blackwidow.rules) grants access to the mode-control interface on full-size models. It does not grant access to keyboard events.

**Onboard profiles, audio and lighting** have a separate timing option. **While focused** follows the active window. **While running** activates on launch and restores on exit. Existing links retain their timing. An onboard link selects a previously stored slot and restores the previous one unless you switch manually. Physical slot cycling still works with UnSynapsed closed on supported devices. Automatic app detection requires UnSynapsed to be running.

On supported multi-slot mice such as the **Naga V2 Pro**, a slot switch can also release a local profile’s live buttons or DPI. UnSynapsed remembers that active profile for the duration of the game, even when the game uses the current slot. It can return after the last linked game if the same mouse, slot, local profile, approvals and original live values still match. A manual switch takes priority. A reconnect, edited mapping or external sensitivity change can cancel the return. No macro is uploaded.

**Link profiles already stored on the device**

1. Connect the device over USB or its receiver. In **Linked Games**, add or edit the program and choose its executable.
2. Under **Onboard profiles, audio and lighting**, select **Read onboard slots** next to the device. On a Naga V3 Pro, slot 1 is always called *Default*. If you only see one slot, save your other profiles to separate slots first.
3. Choose a slot for the program. Leave **Local profiles** empty for the same device. Select **While focused** for Alt+Tab switching or **While running** for launch and exit, then save. You can assign different programs to different slots.

Reading the list leaves the device unchanged. A link to an existing device slot can work on a fresh installation without a local copy. UnSynapsed checks the stored slot before switching. If you replace a profile, read the slots again and update the link.

For a **Naga V3 Pro** over Bluetooth, save the onboard profiles over USB or the receiver first. Switch the mouse to Bluetooth and choose **Devices & Modules > Scan paired Bluetooth**. Linked Games uses your saved names and checks the slot numbers on the mouse. Bluetooth cannot verify the contents of a slot. If another computer changed them, check your links over USB before using them again.

### Wayland input setup

After choosing an executable in **Local key playback**, **Local button playback** or **Linked Games > Local input profiles**, choose **Check Wayland** beside that link. The check lasts 30 seconds and grants no access. It checks the program file, focus detection, window identity and your unlocked login separately. If a rule depends on fullscreen, a missing fullscreen signal can leave that rule inactive even when focus works. **While running** links can still change supported lighting, audio or profiles without enabling local input.

For software mappings the check compares the selected keys and buttons with the controls reported by each device. It lists the matching input permissions and flags missing, ambiguous or incompatible controls. The check reads no keystrokes. Exclusive access and the exact game window are verified during playback. A reconnect, replacement input path or lost permission ends the current filter. Review the connection before retrying.

For a device paired to a USB receiver, Linux exposes the receiver as the input. Any device on that receiver can send the selected controls. Review that scope before enabling a link. Changing the paired slot or the receiver requires a new review.

For a Bluetooth mouse or keyboard, scan the paired devices first. Open **Linked Games > Local input profiles** and use **Check Wayland** on the link. UnSynapsed checks the selected BlueZ device and adapter against Linux’s input interface. If either identity is missing or the controls are ambiguous, the mapping stays off. Use USB or the original receiver if available. The Bluetooth check grants no permissions.

In **Settings > Devices > Wayland**, optionally select your USB device or receiver, then choose **Check Wayland**. This checks the focused application, desktop portal versions, write permission for `/dev/uinput` and read permission for each input interface on the selected device. It never opens an input node, records keys or starts a sharing session. Each row shows a Linux event node, the USB interface number if known, the input type and its current access. A single receiver can have separate keyboard, mouse and media inputs. **Other** can include media controls. The type is a hint. A readable keyboard interface alone doesn’t prove that a particular button will work.

- **Access denied** on an input interface or `/dev/uinput` affects local input. Switching existing onboard slots, audio or lighting does not need those permissions. For a **While focused** link, check **Focused application** and the [focus helper](../integrations/wayland/README.md#check-a-link) first.
- **Unavailable** means UnSynapsed couldn’t verify the node. For a disconnected device, reconnect it and run the check again. If `/dev/uinput` is missing, check that your distribution provides the uinput module.
- Event numbers can change after reconnecting. Run the check again before relying on a device path. Never grant access to every input device.

If the desktop asks for an app ID, run **Check Wayland**, choose **Add portal entry** and retry the shortcut or capture. This creates a hidden file for your current executable at `$XDG_DATA_HOME/applications/io.github.remesis.UnSynapsed.desktop` (usually under `~/.local/share/applications`). It doesn’t start the app at sign-in or grant permissions. Choose **Remove portal entry** before moving or deleting this copy. UnSynapsed leaves different entries untouched.

A portal version indicates an available interface. Approval and the capabilities of that session still matter.

- **GlobalShortcuts** registers desktop shortcuts. **RemoteDesktop** sends input with your approval. **Clipboard** and **ScreenCast** provide text and display features. A missing portal does not prevent ordinary onboard configuration.
- On GNOME and Plasma, expand **GNOME and Plasma focus helpers**. Select an existing parent folder and choose **Export**. Open `focus-helpers/README.md` for [installation steps](../integrations/wayland/README.md). Enable the optional position data before exporting only if you want movement recording or relative playback. Return here to check focus after enabling the helper.

1. Set up focus detection as described in [Linked Games](#linked-games). Use the exact executable and keep your desktop login active and unlocked. On GNOME and KDE, enable [UnSynapsed Focus](../integrations/wayland/README.md). A desktop that reports only fullscreen state cannot authorize a game input link.
2. The selected Razer device or receiver needs read access to its event nodes under `/dev/input/` and output needs write access to `/dev/uinput`. These are separate from hidraw permissions. Use your distribution’s trusted, device-specific permissions. Broad input access can expose typing and uinput can send input to other programs. Avoid running the app as root or granting every user access.
3. Review the link on Wayland, even if you previously approved it on X11. Open the game, release the selected controls and leave UnSynapsed running. The app checks the selected connection and takes exclusive access to matching interfaces while focused. It forwards unrelated input on those interfaces through virtual devices. UnSynapsed stops if the input is ambiguous, another app owns it or a controller shares the interface.
4. On supported USB keyboards, **Gaming Mode** can also block selected shortcuts for the current session. Start it separately on the device page. Stop it before assigning the same inputs to a linked game. A device with onboard support can use its own settings without this software routing.

If Linux reports two typing interfaces on one keyboard, go to **Settings > Devices > Linux device permissions > Wayland keyboard interface**. Select that keyboard, hold Left Shift on it and click **Identify**. Wait for the result before releasing Shift. This checks the current state twice without capturing a stream of keystrokes. Exactly one of the two interfaces must respond. Then restart the shortcut block or refocus the linked game. **Reset** forgets the selection for future activations. Disconnecting the keyboard or exiting UnSynapsed also clears it. This check cannot grant input permissions or choose between unrelated devices.

### Wayland shortcut source

The default for **App Shortcuts** is the desktop’s Global Shortcuts portal. Approve the requested key and keep the suggested mapping. Profile, lighting, launch and recording shortcuts work with that permission alone. UnSynapsed requests only the input types used by approved shortcuts through Remote Desktop. A keyboard-only macro needs keyboard access, scrolling needs pointer access and macros that only change profiles or audio need neither. Device actions inside macros require a verified active window. Use **Retry Wayland access** if a request expired or the service restarted.

If your compositor lacks those portals, open **App Shortcuts > Wayland without desktop portals**, select one connected Razer USB device and choose **Use this device for this session**. This is a separate opt-in. A denied portal request never switches the source. Choose **Use desktop portals** to switch back.

- Choose an unused F13–F24 trigger without modifiers. UnSynapsed listens for the assigned keys on that device only. The key still reaches the desktop and other apps. For example, some layouts map F20 to microphone mute. The app skips recognized system actions. Choosing a dock or shared receiver includes the devices on that USB input. The first keyboard interface to send a shortcut owns that key until the listener stops. This keeps a second copy of the same report from firing it twice. Use a separate receiver or cable if you need to isolate one device.
- This option needs a local unlocked session with logind and read access to the selected event node. To send input, set up [focus detection and uinput](#wayland-input-setup). Locking the desktop or disconnecting the selected device stops the listener. Review the device and retry after unlocking or reconnecting. Restarting the app restores the portal default.
- Text playback replaces the clipboard and requires the compositor’s ext-data-control or wlr-data-control protocol. UnSynapsed only offers the requested text. It never reads an existing selection. Absolute positions need one connected display. Adding another display stops absolute pointer playback until you review the setup.
- The USB source cannot receive shortcuts from a second keyboard or another app. Switch to portals to use those triggers or a Blade’s software multimedia row.

## Sharing local profiles

Open **Export** in the profile menu to share local profiles for one model. Choose up to 512 profiles per `.unsynapsed` file, including any required profiles. You can pick a smaller group from a larger library. The file includes the selected macro assignments and their dependencies. It excludes onboard slot ownership and desktop permissions.

For the Naga V3 Pro, choose **Bluetooth Low Energy** to share profiles from the Bluetooth editor. USB and receiver connections share a separate set of profiles, even when the names match. Import the file through the same editor that exported it. Pending profile switches stay in the source workspace. If an otherwise identical local draft has a pending switch, the import gets a separate name so you can review the original draft independently.

Use this file to move profiles between installations of UnSynapsed. Synapse 4 packages are import-only. Keep the original `.synapse4` file for use in Synapse. UnSynapsed verifies its own file before saving. Renaming it cannot recreate vendor settings that were unavailable during import.

Keep either profile format at or below 32 MiB. A compact file with many actions or deeply nested settings can also exceed the import limits. For a large library, export smaller groups of profiles.

Review the assignment totals for the standard and Hypershift layers on either side of a transfer. Expand **Macros** for names, folders and step counts, including nested macros. Delays count the stored rows before playback repeats. Anyone with the file can read recorded keys, text, launch targets and commands. Clear a macro to leave out its assignments. Another selected macro can still require it.

- **Include application lists** keeps Smart Polling filters and scroll wheel app names. Leaving it off disables their rules in the copy. A filtered game rule never becomes a rule for every full-screen app.
- **Include audio device IDs** carries local endpoint references. Otherwise, choose mixer devices and speaker pairs again after import. Mixer levels, effects and internal routing are retained.
- Turn off **Include custom device images** to leave out Switchblade artwork and microphone display frames.

Application lists and audio devices are off by default on export and import. Check the options again after changing the profile selection.

For a keypad with local maps, choose **Include entire bank** to keep all local keymap switches. To share fewer profiles, include the target of each numbered switch and uncheck switches you want to leave out. Next, Previous and cycling depend on the order of the entire bank. When a different local bank uses the same name, the incoming bank gets a numbered copy. These mappings remain local.

If **Perfect 180** uses a game file, the exact path stays private unless you select **Include Perfect 180 game paths**. Review the paths before sharing or importing. The direction and report count travel with the assignment. Choose a game on the new computer and confirm the assignment before enabling it. Reimporting matching settings preserves any approval you already granted on that computer.

## Migrating from Synapse 2

1. Open **Settings > Profiles > Migrate Synapse 2 or 3**. Choose a `.RazerSynapse` archive or the folder for one account. On Windows, look under `%ProgramData%\Razer\Synapse\Accounts` for the folder containing `Devices` and `Macros`. A private copy works too.
2. Select **Preview**. Pick the profiles to keep. UnSynapsed matches the device ID and reads supported key, button, media and macro assignments from the active keymap. For devices with multiple programmable key pages, it needs a single identifiable active page.
3. Choose **Review import** and check the names and skipped assignments. Choose **Add to this workspace** to save local copies. This keeps the source files and existing profiles intact. It does not write to the device or turn on playback.

You can also open one profile XML file or a `Profiles` folder. UnSynapsed only reads what you select. For macro assignments, choose a source containing both the profiles and their matching macros. A macro with the same name in your library cannot fill a missing reference.

Other device settings such as lighting and DPI stay unchanged. Recreate program launches and [Linked Games](#linked-games) associations yourself. Check the active profile on the device page and review local playback for any keys that need it. For standalone macros, use [Import macros](#importing-macros).

## Migrating from Synapse 3

1. Open **Settings > Profiles > Migrate Synapse 2 or 3**. Choose a local `.synapse3` ZIP archive or one account’s `Emily3` folder and select **Preview**. Leave the archive intact. You can use a private copy on another computer.
2. Pick supported profiles, macros and Studio scenes. The initial selection is empty. A profile brings along the macros its assignments need. **Select all** covers the matching items in the current tab, including other pages.
3. Choose **Review import** and check the final names, skipped fields, animations and keymaps. **Change selection** uses the same copy of the source data. Cancel and start over to read more recent changes.
4. To review a game association later, use **Choose an application** for that title and select the matching local executable. You can leave every game blank. The preview uses only filenames from Synapse. It ignores old paths and launch commands.
5. Choose **Add to this workspace**. UnSynapsed keeps your existing settings, reuses identical drafts and renames conflicting additions. It saves the original local files together in a private [recovery folder](#portable-backup-beta) first. Keep this folder private.

Saved suggestions appear under **Linked Games > Synapse 3 links awaiting review**. They stay off and do not start monitoring a program. Choose **Review**, select the actions you want, then save the link. [Approve local input](#linked-games) separately. **Dismiss** forgets the suggestion without removing a saved game or profile.

For the Naga V3 Pro, a Bluetooth game suggestion points to the Bluetooth editor even if a USB or receiver profile has the same name and ID. If the import renames the Bluetooth draft, the suggestion follows its new name.

Some models, XML versions and assignments have no supported conversion. UnSynapsed skips ambiguous links and macros that require launch commands. Check [Studio lighting](#import-studio-lighting) for effects that need adjustment. The source is read-only. Migration never writes a profile to hardware.

## Moving device profiles from Synapse 4

Choose **Settings → Profiles → Import Razer profiles** to import supported models and the macros their assignments use. If Synapse is unavailable, use a [copied database](#copy-a-synapse-4-database-from-windows). To include standalone macros, use **Open setup** or **Macro → … → Import**.

Open **Synapse import details** in the preview to check each selected profile. For multiple profiles, search by name, device, USB ID or source field and use **Show omissions only** to find entries that need attention. Changing this filter leaves the import selection alone. Updating the preview after a selection change rebuilds the details from the same snapshot. The same review is available for `.synapse4` profile files.

- **Converted fields** contributed at least one value to the draft. A group can be partially converted. The preview counts assignments separately and lists any automatic name changes.
- **Incomplete or invalid** includes empty values and settings rejected by the device’s importer. Check the warnings for extra detail.
- **Disabled or superseded** includes saved values with a switch turned off, and older fields displaced by a newer setting.
- **Unsupported or unchanged** means the group supplied no distinct value. A copied default or an unrecognized field can both produce this result.

The review shows the original field names so you can compare them with the source. Large imports can reach the review limit. The preview counts fields or profiles it could not inspect. Keep the originals until you have checked the drafts.

On the Naga V3 Pro, Bluetooth profiles have their own editor. USB and receiver profiles share a separate editor. When the database has a Bluetooth profile list, the Bluetooth editor reads that list. Older databases may have only a shared list. Open it from the Bluetooth editor to make Bluetooth drafts. A switch can suggest a profile only when the account, editor and profile ID all match.

**Pending profile switches** lists buttons that refer to a profile ID. Check the source device, profile, plate or key, and layer. The suggested name follows the destination's ID through renaming during import. A missing, unselected or ambiguous destination stays unresolved. Choose another local profile or check **Skip** for individual buttons. Changing the import selection can reset these choices, so check them again before saving.

Return to **Settings → Profiles → Pending profile switches** to change or remove suggestions. They stay on this computer and cannot switch anything by themselves. To bind a switch, edit the button in **Customize**, choose the profile or inter-device action and open **Local profile**. Confirm the target, foreground application and any lighting scene, then review the assignment before saving. A lighting ID is only a reference. Existing numbered slot actions keep their slot. Reassigning a button retires its pending switch.

On supported mice, review the wired and wireless polling rates separately. The Smart Polling panel on catalog models also shows whether in-game switching was enabled in Synapse when that information was available. Importing a profile never starts automatic switching. To use it, connect the mouse, check the rates for that connection and turn on Smart Polling. For a dedicated Naga V3 Pro profile, review the saved switch before applying the profile.

Keyboard dimming and sleep timers retain their enable switches and delays separately. A saved delay can remain in the profile while its timer is off.

[Seiren Emote audio levels](usb-audio.md#seiren-emote) appear beside the manual USB audio controls for comparison. The named reference levels remain separate from the display animation and the live microphone and headphone channels.

Importing keeps the assignments local. On supported mice, select the profile in **Customize**, open **Activate local assignments…**, review the listed buttons and any DPI change, then choose **Activate locally**. This uses the attached side plate and leaves stored profiles unchanged.

When you manually activate a local profile on a supported mouse such as the Basilisk V2 or Naga V2 Pro, UnSynapsed reuses macros with matching names and events. Over USB or the mouse’s own receiver, you can review and confirm any missing uploads. New copies use free onboard macro storage and keep existing versions. Keep the mouse connected until verification finishes. Choose **Preview without switching** to edit the profile or set up a local game link without uploading. Import, reconnect and game links never upload missing macros.

Repeat imports skip identical entries. Macros with different names stay separate even when they play the same events. Different profiles may refer to each name. Matching catalog profiles can gain settings missing from the earlier import. Conflicting saved values produce a numbered copy so existing edits are preserved.

If you import **Desk** and **Desk (2)** together, a conflicting **Desk** skips the number 2. This keeps the two switch targets separate even if their settings match.

On a first import, the selector uses the active Synapse profile when available. Imported values are local until you apply them. On subsequent launches, [verified selections and settings can resume](#what-happens-on-reconnect). Choose **On mouse** or **On dock** to see the latest device reading.

In the dedicated mouse and dock editors, clicks and slider releases save the changed settings to the named profile in the selector. **Customize → Save** saves one button on the current layer. Calibration requires confirmation. Mouse and dock profiles are separate. Choosing **On mouse** or **On dock** lets you edit the device without changing a named profile.

When connected, UnSynapsed sends edits for the active profile to the device. If the device rejects a change, the local profile keeps the edit. Open a button to see the last assignment read from the mouse. **Use current mouse setting** removes its local override. The profile switching action [cycles onboard slots](#switching-profiles-with-both-apps-closed).

To inspect a profile without activating it, choose **Preview without switching**. Refreshing the device also leaves it unchanged. To replace the whole set of mouse settings, choose **… > Device options > Write all settings** and review the confirmation. If a different profile owns the active slot, use **Onboard profiles** to review the destination first.

To import just one catalog model, use **… > Import Razer profiles** on its device page. The Naga V2 Pro importer handles connection-specific DPI and polling, sleep, battery thresholds, supported lighting, both tracking modes, wheel stages, custom haptic curves and scroll options. Choose **Scrolling** and read the wheel before applying a draft. Browser detection uses a local Windows rule and a list of applications. The lighting editor can apply static, single-color breathing and spectrum effects to the live logo and backlight after confirmation. Other settings can remain local. Inspect the device page and the import report before replacing your controller.

The **V3 Pro** importer keeps separate wired and wireless polling rates, smart polling, Smart-Reel, lighting options, tracking distances, supported body and plate assignments, keyboard modifiers and named macro references. Dock lighting is separate. Editing V3 lighting activates the relevant host rules. A full V3 profile can include saved calibration. Review the confirmation or apply tracking separately in Calibration. Linked games and Studio timelines are separate from mouse profiles. [Import Studio lighting](#import-studio-lighting) from a lighting export. Identical names alone do not establish a macro match.

In the V3 editor, local macro bindings follow the saved name. When you save a button, UnSynapsed checks the event sequence against the mouse. It reuses exact matches and asks before uploading a missing macro into a free slot. Cancelling leaves the local assignment in place. A conflicting same-name sequence stops the operation. Earlier writes can remain if an upload or another step fails. Keep a backup of the whole local library before removing Synapse.

## Importing macros

1. Close the source app so it can finish saving. Keep the originals until you’ve checked playback.
2. Choose **Macro → … → Import** and select an installed library. No export is needed. If you just moved a library into place, choose **Scan again**. You can also browse to a file or folder and choose **Review import**. For Synapse 4 device profiles and their macros together, use [setup](#first-launch).
3. Search the preview and select the macros you want. A selected macro brings along any macros it calls. Check warnings about skipped macros, inactive actions and key codes, then choose **Import**. This saves a local copy. It never runs actions, changes the source files or writes to your device.
4. Check the timeline and set the playback option when you [assign the macro](#editing-and-recording-macros). A source app can store repeat and toggle behavior on the button instead of in the macro. Those button assignments don’t come with a macro library.

### Supported macro sources

| Source | Installed library | Files you can open |
| --- | --- | --- |
| Synapse 4 | Windows and Mac AppEngine databases | Copied database folder containing `CURRENT`, `.synapse4` packages with macros, XML or JSON |
| Synapse 2 and 3 | Windows account macro folders, Synapse 3 migration backups, Synapse 2 for Mac with the verified v1.87 storage models | XML, `.RazerSynapse`, `.synapse3`, or a ZIP with `Macros/*.xml` |
| Logitech G HUB and Gaming Software | G HUB settings, Gaming Software profiles and onboard backups | `settings.db`, `settings.json`, macro card JSON, profile XML, `.lgp`, supported `.dat` backups |
| Corsair CUE and iCUE | Saved profiles and action libraries | `.cueprofile`, `.cueprofiledata`, `.cuelibrary`, older `.act` and `.prf` files |
| SteelSeries GG and Engine | GG, Engine 3 and Engine 2 databases | `database.db`, `SS.db` or Engine macro JSON |
| ROCCAT and Turtle Beach | Swarm and Swarm II macro libraries | Swarm `.dat` or older ROCCAT INI records |
| Glorious CORE | Current macro library and legacy data stores | `Macros.json`, CORE JSON exports or `MacroDB.db` |
| UnSynapsed | Your current library stays in place | Saved library or current macro JSON, XML |

Discovery checks known locations on this computer. Moving from another OS? Copy the library with the source app closed. Keep database sidecars beside the main file. For Swarm, keep `custom_macro_list.dat` beside `macro_list.dat` when present. The importer uses that index to leave out unchanged factory groups. Folder import checks the selected directory, without searching subfolders. Select individual files for exports with custom names.

Supported events keep their order, timing and loop structure where the source records them. A macro with an unsupported action may be skipped, and inconsistent files can stop the import. Launch and command rows remain inactive. Identical reimports are skipped. Different macros with the same name get a numbered suffix. Import callers and targets together so renamed links follow the right copy.

The preview names failed Synapse macros and the callers that need them. It can still offer independent macros from the same selection. Missing, ambiguous or cyclic references never borrow a macro from your local library. Review the warnings before saving the remaining macros. Oversized inputs and invalid archives can stop the whole selection. If a Synapse macro failed, `--import-macros` leaves the library alone so you can review the subset in the app.

When the preview finds **Macros with matching actions** under different names, it keeps both by default. Choose **Reuse** to point incoming assignments and calls at an existing macro. Review the updated preview before saving. Reuse leaves existing macros and assignments alone.

For a `.synapse4` file, [setup](#first-launch), the Macro picker and the profile importer offer the same conversion choices before preview. When importing profiles, the options follow the selected assignments. With several share files, set each one separately. UnSynapsed keeps the editor’s authored timing by default. Choose **Include Synapse playback delays** to add short pauses to Standard macros and 500 ms after each text action, including before Return. A pause you added yourself remains a separate delay. An existing playback timeline from a local database keeps its original waits. XML and native backups keep their own timing.

Check **Use older wheel codes (6 up, 7 down)** only if those wheel actions were recorded as vertical scroll. For movement, enter the recording screen’s pixel dimensions and scale. For screen positions, set **Source screen origin** to the top left of the recorded display in desktop coordinates. A display to the left of the main screen can have a negative X. Keep (0, 0) for coordinates already measured from the corner of the display. Playback maps the positions to the local screen. Foreground positions scale to the window at playback. Start-point movement uses logical offsets from the initial cursor position. Check recordings that cross monitors with different scaling. The file cannot establish per-monitor calibration or convert pixels to onboard mouse counts.

Older XML files may use keyboard scan codes and different mouse button numbers. Keep the original version tag. Check the key names, scroll directions and movement mode in the timeline before assigning an imported macro. Mixed movement modes cannot share a single XML macro. Use JSON to preserve the complete timeline.

Synapse 4 XML can omit the macro type. If rows identify **Hold** or **Release**, UnSynapsed restores all three sections in playback order and keeps empty sections. It rejects incomplete or conflicting phase labels. With no type and only zero labels, it reads an ordinary macro. Prefer the local database or JSON for a sequence, a Press-only phased macro or a file with missing key states.

On Wayland, importing or exporting screen and window movement in XML uses the current display’s pixel dimensions. If there’s more than one output and the source lacks screen dimensions, use JSON to keep normalized coordinates. Converting a file does not request the pointer position or a focused window.

Use **… → Export → Export saved library JSON** to back up saved macros, sections and folders. **Export current JSON** includes unsaved edits and saved macros the selection calls. UnSynapsed reopens the JSON to verify it before finishing. You can also export compatible events as XML. Some Synapse versions skip multimedia rows in XML. Files go to the local `exports` directory.

When a macro calls another macro, review the XML choices before exporting. **Export linked XML** writes the calls and all their targets as separate files. Synapse may assign a new ID to each file it imports, which can break those calls. **Export standalone XML** copies the called rows into each caller. Exporting the current macro then produces just one file. When exporting the saved library, select each file in the preview to inspect its rows. Future edits to a child do not change these copies.

Standalone export keeps compatible loop counts, movement samples and button holds. It rejects incomplete gestures, phase or sequence boundaries, unsafe overlaps, unsupported XML rows and timelines over 8,192 expanded events. Large groups may need separate exports. UnSynapsed reads back each proposal before offering it. Check the result again in the receiving editor, particularly text, commands, timing and multimedia rows. Keep a JSON backup to preserve editable links.

### Editing and recording macros

Open **Macro → New Macro**. Choose the macro type in **Record ▾** before adding actions.

| Type | What a button press does |
| --- | --- |
| Standard | Plays the timeline. Choose the playback option when assigning it. |
| Sequence | Advances one command per press and wraps after the last. A paired keystroke or click appears as one command. A linked sequence adds its commands in order. A loop runs as one press. |
| Phased | Runs **Press**, repeats **Hold** while pressed and runs **Release** when you let go. Select a section to add, record or clear its actions. |

Sequence and Phased use **Play in UnSynapsed**. Keep the app running for these and other desktop actions.

If a macro contains only a press or a chord with no release, **Hold until release** in **My Macros** or **Key Binds** can turn it into a Phased macro. Check the generated Press and Release rows, save, then assign it. For an ordinary click, add the missing release instead. The editor explains which row blocks playback.

#### Record a take

- **Record ▾** sets the countdown, recording shortcut and destination. Click **Record** or use the shortcut with the editor focused. The take goes after the selection or at the end. Choose **Choose a key after recording** to go straight to assignment after saving.
- Choose a recording key that is free under **App Shortcuts**. If an older recording key conflicts, the enabled app shortcut keeps that key. You can still click **Record** and press Escape to stop, or choose another key.
- In **This window**, Escape or a focus change stops recording. On compatible keyboards you can arm the on-the-fly key for one take. Use the same key to stop and choose the destination.
- Check the stop reason and elapsed time. A focus change, display change, full input buffer, read error or limit can leave an incomplete take. The editor reserves room for releases within 8,192 events. A synthetic release or a measured pause shortened to 60 seconds also marks a take for review. Incomplete drafts stay unassigned. On-the-fly recording discards the take if you press Escape, switch windows or reach the two-minute limit.
- To record in a linked game, pick the game, up to 16 keys and a free function key. Click **Arm**, focus the game and press the function key to start or stop. Capture includes mouse buttons. Switching windows ends the take. Enable **Record wheel in game** to include discrete wheel turns. They still reach the game. On X11, wheel recording requires XInput 2.1.
- The focused Windows editor uses the original key and pointer message times when available. Game wheel turns keep timing within each batch. Events without timestamps use the frame or sample time. Game keys and buttons are sampled, so a quick press and release can fall between readings. Check the timeline before using a recorded shortcut.
- **Wayland** · Use the exact game executable in Linked Games and [enable focus detection](#wayland-input-setup). Pick the USB keyboard or keypad for the selected keys and a USB mouse if you want its buttons or wheel. You can also select a supported dock or receiver. Devices on that receiver can send the same keys. The app requires an unambiguous pointer for mouse buttons and wheel turns. Approve the recording key in the Global Shortcuts prompt or [choose a USB source](#wayland-shortcut-source). The take needs read access to the selected input nodes. It does not block input or require a virtual device. To include cursor positions, use Hyprland or enable the [pointer helper](../integrations/wayland/README.md#optional-pointer-support) on GNOME or Plasma. Losing focus, locking the session or disconnecting a selected device ends the take.
- Each Standard macro remembers its recording delay mode. Choose recorded, fixed, randomized or no delays. The duration and random range are shared. These choices affect future recordings. Random ranges vary on each local playback. The timer shows the full range, including loops. **Freeze** samples each selected range once for a fixed timeline you can upload.
- For pointer movement, **Screen** uses absolute positions. **Scale window to screen** maps the editor to the full display. **Foreground** scales to the active window and **Start Point** measures from the initial pointer position. All three use local playback. On a mouse with compatible onboard macro storage, add **Cursor Position** and choose **Use mouse delta** to send signed X and Y counts instead. Each step moves from the current position. For example, X 2000 and Y 0 requests horizontal movement. The angle depends on the game and sensitivity. Test in a permitted setting before relying on it. You can bind separate macros in different onboard slots and switch slots on the mouse. Use JSON to preserve these steps when exporting.

#### Edit the timeline

- Click an **Add** item to insert it after the selection. Drag to the green insertion line to place it elsewhere. Click a value to edit it. Hover a press or release to see its partner. Changing a paired input updates both ends.
- Drag the eight-dot handle to reorder. Use checkboxes for separate rows or Shift-click a range. Right-click a row or selection to cut, copy, paste, duplicate, delete or select all. You can also use Ctrl+C/X/V to copy, cut and paste, Ctrl+D to duplicate, Ctrl+Z to undo and Ctrl+Y to redo. Use Command on macOS.
- **Loop** inserts Start Loop and End Loop. Add actions between them or choose **Wrap in loop** for a selection. Click either marker to set 1–99,999 total passes. Removing a marker removes its partner and keeps the enclosed actions.
- **Macro** links a Standard or Sequence macro to another of the same type. **Insert copy instead** makes independent rows. Upload checks for missing or circular references and expands loops and links before checking the 8,192-event limit. Older unverified references need to be reselected or imported together.
- **Media Key** includes microphone volume and mute. The combined mute option mutes both the default microphone and output if either is live. Using it again unmutes both.
- **Switch Device Profile** selects an existing onboard slot, steps through linked profiles or [switches a local input profile](#switch-a-local-profile-with-a-shortcut) in one program. To also start a saved scene after the profile change, set **Switch lighting with this profile**. **Switch Lighting** plays a scene independently. Choose local targets for imported switches. Both actions require **Play in UnSynapsed** and stop the macro on a failed switch. They never upload missing profiles.
- Select a paired key press or release and use **Hold with…** to hold another key across the same interval. The timeline shows both presses and releases.
- **Save** updates the local copy. Launch targets and command strings stay as data. Macro playback never runs them.
- **Text** in onboard macros and local key mappings uses physical US keyboard positions. On a different layout, keys such as Y and Z, punctuation and accents can produce different characters. For literal text, choose a desktop macro shortcut. Windows and macOS use Unicode input. Linux replaces the clipboard and sends Ctrl+V, including for ASCII. Check the destination before approving. If you previously approved an ASCII macro as physical keystrokes, review the shortcut again before using literal text. Onboard assignments stay as they were.

#### Assign or remove a binding

Open **Playback routes** in the timeline to check the complete draft, including linked macros. **Onboard format** estimates the encoded size. The selected device still needs the matching storage and trigger. **Local key remapping** checks what a device control can play through the app. **App shortcuts** checks the separately approved desktop route, including literal text and device actions. If a check fails, look for the original row or called macro in the message. Saving a draft never starts playback.

Each compatible local route shows how many rows count toward its limit after expansion. Requested delays include waits from nested macros, loops, recorded paths and double clicks. For a sequence, the range covers a single press, from the shortest command to the longest. For a phased macro, Press, one Hold pass and Release each have their own range. The preview sends no input and excludes scheduling time, repeat gaps and the time you keep a trigger held.

1. Choose **Assign to device…** or **Save and assign…** in the timeline, or use **Key Binds → Add Key Bind**. Select the device, profile, layer and playback option. Click the control on the diagram, choose it from the list or use **Select by pressing a key** where available.
2. Choose **Assign in Customize**, review the selected control and click **Save**. A new onboard upload requires confirmation. A name alone cannot verify an onboard copy. Use the memory icon to review slots and **Write new to mouse** for a separate copy on supported mice.
3. To clear a local binding, open **••• → Remove Key Bind** on its card and review the target. Onboard actions stay in place until you update the device. Shared keyboard shortcuts are managed separately under **App Shortcuts**.
4. If deletion is blocked, check the named profile, shortcut or calling macro. Save any reassignment first. Removing a local macro leaves onboard copies intact. Deleting a folder can keep the macros or remove its contents together.

#### Check macro storage

Connect a supported device in standalone mode. In **Macros**, open the memory icon and choose **Check macro storage** for that connection. The check reads the live assignments and saved profiles. It can take a minute. The report lists observed macro IDs and the profiles that reference them. A missing macro may still have an assigned button, so its ID stays reserved. If a scan is incomplete, the number of free IDs stays hidden.

**Available now** is the space an upload can use. The estimate for a separate copy includes the header and full storage pages, so it can exceed the encoded event size. A profile save can reuse an existing verified copy. Some devices report deleted space separately as **Recyclable**. UnSynapsed leaves it alone. If an upload will not fit, keep the macro local or simplify a copy. The app checks the current inventory again before writing.

#### Play in UnSynapsed

Local playback accepts up to 8,192 expanded events. A phased macro needs a control with a release event. A sequence advances one command per press. Local repeats allow 10 ms between passes and the local player queues up to 32 requests. Delays are requested intervals. Scheduling, focus checks and device actions can make delivery slower. Desktop macro shortcuts stop after two minutes or if access ends. A verified target window must keep focus. Some Wayland portal sessions can follow focus to another window.

Some devices can save a key assignment but have no storage for macro actions. For compatible controls, **Customize → Macro** and **Key Binds** select **Play in UnSynapsed** automatically. Choose **Use macro**, review the proposed function key, then **Save**. If the button says **Save locally**, read the device controls or apply the saved profile to the device before testing.

Keep UnSynapsed running, including in the tray. The device sends a function key and the app plays the macro. By default, the same key on another keyboard can also trigger it. The [Wayland USB option](#wayland-shortcut-source) listens only on your selected device. Review the shortcut again after editing the macro. On devices with onboard macro storage, you can still use hardware playback with the app closed.

Linux works without OpenRazer. Check [device permissions](#linux-device-permissions) if the app cannot read the button.

- **X11** uses a local key grab and XTest. Playback stops when the active window changes.
- **Wayland** uses the desktop’s Global Shortcuts and Remote Desktop portals by default. A [USB shortcut source](#wayland-shortcut-source) is available on desktops without them. Approve the suggested shortcut and input control. Ordinary key, button, wheel, media and delay steps require no screen sharing. Some layouts display F13 as Tools. If access was denied, use **Retry Wayland access**.
- For buttons that require a desktop shortcut, **Save Draft** is available while Wayland approval is pending. It keeps the macro name and playback method in the local profile. The button stays unchanged. Reopen it, select **Use macro**, approve the shortcut and save to activate it.
- Wayland playback stops on a window change when [focus tracking](../integrations/wayland/README.md) is available. With portal access alone it can follow focus. Stay in the intended app. Text shortcuts and macro steps that need the clipboard require both verified focus and clipboard access. UnSynapsed offers the new text and sends Paste. It never reads the previous clipboard. Device switches also require verified focus.
- For pointer positions through the Wayland portal, choose one monitor when prompted. UnSynapsed uses its logical dimensions without reading video frames. Positions relative to the window or starting point also need a matching monitor and [pointer support](../integrations/wayland/README.md#optional-pointer-support) from Hyprland or the optional GNOME or Plasma helper. If the desktop cannot grant a required permission, the macro stops before its first step.

### Onboard macro slots

Before uploading new macros, UnSynapsed checks both layers on the active mapping and all five saved profiles. It includes the body switches and all three side plates. A slot referenced by any button stays reserved even when the macro library lists it as free. One scan covers an entire upload batch and can take a minute over a dock. Keep the mouse awake. Avoid changing mappings in a second controller while writing.

An unknown button action could reference a slot that appears free. Upload stops and identifies the profile, layer, button and action code. Review the assignment before retrying.

**Delete** reads the onboard macro before displaying the confirmation. Check its name, slot and assignment warning. The app reads the metadata and event bytes again after confirmation and stops if the macro or connection changed. Some firmware reports a stale layer, so the number of affected assignments can be unknown. Deleting an onboard macro leaves the local library intact. If a previously confirmed assignment count changes or becomes unavailable, refresh and review the deletion again.

### Interrupted onboard writes

Exit other device managers before saving profiles or macros. A slot can change while UnSynapsed reads the list. If the list changes, refresh and check the destination again. If creation was interrupted, inspect the slot before retrying, even if it was empty when you started.

An upload can finish on the mouse even if the last acknowledgment is lost. UnSynapsed checks the stored content and metadata before deciding whether the upload succeeded. If a reply is lost mid-upload, the last attempted chunk must be completely present or unwritten. Automatic cleanup requires a confirmed partial copy with no button references across all profiles and layers. If ownership, contents or assignments are uncertain, UnSynapsed leaves the slot alone and reports its ID. Refresh and inspect that slot before retrying. Save your local draft before writing to the mouse.

## Dedicated mouse and dock controls

This table covers the Naga V3 Pro and Mouse Dock V2 Pro editors. For other devices, see [Editing a catalog device](#editing-a-catalog-device).

| Area | What you can change |
| --- | --- |
| Buttons | Body controls and 2-, 6- and 12-button plates, normal and HyperShift layers, shortcuts, media, turbo, clicks, DPI clutch and stages, profile functions, macros and wheel mode |
| Macros | Record in this window or arm selected inputs for a linked game. Edit, export and assign macros. Upload compatible actions with confirmation. Sequence, Phased and desktop actions need the app running. |
| Sensitivity | One to five DPI stages, independent X/Y values, active stage and connection-specific polling. The V3 Pro supports 100–50,000 DPI and up to 8,000 Hz when paired alone to a Mouse Dock Pro, Mouse Dock V2 Pro or HyperPolling Wireless Dongle. Cable and bundled receiver go up to 1,000 Hz. |
| Smart polling | Use a separate rate when a full-screen app is in front. Optionally restrict it to a comma-separated list of exact app names. Leaving the list empty includes full-screen video and other non-game apps. |
| Wheel | Below the V3 button diagram in Customize. 24-step tactile, 48-step precision tactile, free-spin, skipped modes, Smart-Reel sensitivity and scroll acceleration |
| Lighting | Logo, wheel, thumb grid and dock. Brightness, static, spectrum, breathing, dual breathing, reactive and wave effects depend on zone support. |
| Power | Sleep timeout and a stored 5–100% low-battery threshold in 5% increments. The optional polling cap runs locally and pauses while charging. |
| Profiles | The main library groups profiles by model. Numbered devices can have [separate libraries](#separate-device-libraries). A profile changes only the button assignments it contains. |

UnSynapsed checks device replies after writes. In the dedicated mouse editor, edits to buttons and the wheel update the active linked slot. **On mouse** also targets the active slot. Edits made in a preview stay on this computer. On reconnect the app verifies the slot before restoring a confirmed assignment. It matches local macros by name and actions. An onboard macro number alone cannot authorize a restore.

Automatic polling requires UnSynapsed to keep running. On Windows it continues in the tray. Under **Settings > Devices > Gaming Mode**, choose **Restore on focus loss** to restore the desktop polling rate, automatic Gaming Mode and Gaming Audio when leaving fullscreen. When off, a fullscreen or borderless fullscreen program starts a shared session that lasts until the triggering process exits or is excluded. Alt+Tab alone does not restore the desktop rate. A separate exact application filter still applies to each dedicated mouse profile. Low battery takes priority over Smart Polling. On normal exit the app attempts to restore the base rate only if the connection, polling selector and last rate still match. On receivers with separate live and stored rates, a temporary override leaves the stored rate alone.

### Lighting and calibration

On keyboards such as the BlackWidow Elite that report one backlight and a separate brightness setting, **Brightness** and the on/off switch use the active keyboard profile. They leave other slots and the current effect alone. If the keyboard cannot report that setting, choose **Read controls** before trying again.

If brightness works but colors stay in your profile, check **Lighting → Quick Effects**. A message with `0F/81` points to the device’s list of effects. A message with `0F/82` concerns its current effect. A failed read by itself cannot identify another controller. Close any other RGB apps that use this device and choose **Read controls**. This checks the current settings without applying your saved color.

On the **BlackWidow V4 Tenkeyless HyperSpeed** or its **Low-Profile** version, connect by USB in wired mode. Check that power saving is off. Press **Fn + Ctrl + 2** on the keyboard to select its built-in Static effect. **Fn + F12** raises brightness. Choose **Read controls** again. If the device still cannot confirm the effect, include the short message next to **Backlight effect** and the connection type in your report. These shortcuts are in the keyboard guides for the [standard](https://manuals.plus/m/2401a536f8a9093b556347e55d983048518ad56c0a9542bbf0ad3c529b5c3551.pdf#page=13) and [Low-Profile](https://manuals.plus/m/424ab8e88452c79edc7e4051c5a4d1d2d2c749ecf251236a17d9afbdd4b18b67.pdf#page=11) versions.

On the Mamba TE, Naga Hex V2, Naga Chroma, Firefly Hard Edition and supported BlackWidow Chroma and Blade keyboards, choose **Lighting** and read controls first. Select a preset and choose **Write lighting preview**. Check the device name and effect before confirming. These devices can acknowledge a command without reporting the previous effect. Check the lights after sending. If the result is unclear, read controls again and explicitly select the effect you want. UnSynapsed cannot recover the old effect or replay this command on wake.

Both Nagas need readings for **Logo brightness**, **Wheel brightness** and **Backlight brightness**. Static, Breathing and Spectrum Cycling apply to the whole mouse. You can still adjust brightness separately.

On a wired DeathAdder Elite, look for **Wheel effect** and **Logo effect**. These controls appear only when both zones report supported effects and brightness. Changes apply live to one zone and are checked against both readings. They stay out of profile saves and automatic restore. If only brightness is available, close other RGB apps and read controls again. Firmware that cannot report both effects keeps the brightness controls.

For **Studio** or **Ambient**, turn on the wheel and logo and choose a visible effect for each. Studio checks both live and stored brightness levels and needs Static support on both lights. You can select either light independently. The other light keeps its previous effect. Playback updates at most four times a second. Stop restores the original effects if the same mouse still reports the expected colors and levels. If another app takes over, check both lights before starting again.

**Kraken V4 X Sensa HD Haptics** (059F), **Kraken Kitty V3** (05B6) and **Hammerhead V3 Chroma** (05B9) can be checked for one USB lighting zone. Turn on lighting and select the built-in **Spectrum Cycling** effect first. Give UnSynapsed lighting control on Windows where available. Studio, Ambient and headset games require the device to report one RGB light, live frames and that exact effect. The check can fail on some firmware. The app checks mode and effect when it starts and stops. Individual colors have no readback. It leaves hardware brightness, saved effects and Cosplay Mode alone. If playback is interrupted, stop other lighting apps and reselect the built-in effect.

For **Mako X** (05AD), connect the speaker to the PC over USB and use its external power adapter. Turn on lighting and select the built-in **Spectrum Cycling** effect. Studio checks for a ring of ten lights and normal power before starting. You can use the ring in Studio, Ambient and Chroma Link games if the checks pass. UnSynapsed can verify the effect when it stops. It cannot read individual colors. The **Mako** (05AB) drawing is available for offline preview only.

On Kitsune, use PC mode, turn on the light strip and select the built-in **Spectrum Cycling** effect first. On Windows, give UnSynapsed lighting control. Studio can then check the 32 lights for software effects, Ambient and Chroma Link games. The app leaves the controller’s brightness alone and checks that Spectrum Cycling returns at its original speed when playback stops. Individual pixel colors cannot be read back. If playback is interrupted, check the strip and reselect the built-in effect if needed. Extended static presets and console mode are excluded.

Use one RGB controller per device. To leave a device to OpenRGB, [turn off lighting management](#desktop-preferences) for its connection.

If your mouse returns to Spectrum Cycling, refresh **Lighting**. Where available, **Restore saved static color** reapplies just the saved color. **Review static color for onboard slot** checks whether you can save it to the active slot. Confirm only after checking the slot and color. Refreshing alone never changes the lights.

On some Basilisk V3 X HyperSpeed receivers (USB ID `00B9`), the wheel reports its live color when asked for slot 1. In this case the review warns that the previous stored color is unavailable. Make a note of the old color before confirming. The mouse can acknowledge the save, but UnSynapsed cannot verify or undo it. Exit UnSynapsed, then turn the mouse off and on to check what it kept. To change it back, select the old color and save it again.

Under **Lighting → Open Studio**, select the keyboard and click a key. If you see only **Backlight**, check the message above the canvas and choose **Check lighting again**. The keyboard must report a recognized layout, matching LED dimensions and custom frame support. **Offline preview** lets you edit individual keys locally while live control is unavailable.

Add **Reactive** and hover over a key on the canvas to preview its fade. Fast, Medium and Slow last 0.5, 1.5 and 2 seconds. For the device’s own Reactive effect, use one visible layer at full opacity for the entire timeline, a fixed color and all the lights in a supported zone.

To have a Wave or another effect switch on and off with Caps Lock, select just that key on the canvas and enable **Toggle layer on selected keys**. Start playback manually. The layer follows the lock indicator when available, including a lock already on when you start. A short tap during a frame transfer or a change on another keyboard can take until the next reading and frame to appear. The animation restarts only when the layer turns on again.

While the window has focus, Windows reports the current lock state to UnSynapsed. In the background, UnSynapsed checks lock indicators on the selected USB keyboard’s primary typing interface only while your session owns the unlocked local console. This check needs no keyboard read or write access. Linux uses the selected keyboard’s advertised LED bits when it can read its input state directly. These paths also support a single Num Lock or Scroll Lock selection. macOS uses the current session’s Caps Lock flag.

Drivers may decline indicator queries. When the indicator is unavailable, the layer starts off and toggles on each detected press. A tap between readings can then be missed. With multiple keys selected, any of them toggles the entire selection regardless of lock state.

Studio imports this combination of selected-key start and toggle end from compatible Synapse effects. Imported Synapse timelines start at 35% brightness. Adjust the level before playing.

For more playback choices, leave that checkbox off. Under **Start**, choose **Timeline**, **Random**, **Press** or **Release**. **Random** chooses a phase once per playback. **Play preview** keeps that phase when you pause, scrub or resume. Choose **Rewind** and then **Play preview** to try another starting point.

For button starts, **Source** can use the selected keys, any mapped key on that keyboard or a copy of the selected keys from another layer. If the source layer changes, pick it again to update the copy.

To light a second device from a key press, connect the keyboard or keypad directly over USB and check its lighting layout. Select the lights on the destination, for example the dock. Set **Start** to **Press**. Under **Source**, choose the keyboard and a key. Expand **Selected keys** to add or remove individual keys. For a second destination, use the same source on another layer. The destination needs a compatible live effect. A drawing or a native preset alone cannot verify that capability.

For a mouse, connect it directly over USB. Under **Source**, choose its name and select one or more **Mouse buttons**. The available choices can include the left, middle, right, fourth and fifth buttons. Try a side button to avoid clicking a control in the app. A remapped button might no longer send its original click. Receiver and Bluetooth connections cannot act as button sources.

Review the source device, controls and destinations under the timeline. Check **Use these controls for this playback only**, then choose **Play** or **Play in sync**. Keep UnSynapsed focused. Switching windows or workspaces, losing a linked device or changing lighting control stops the input session. Release any keys or buttons held at the start before pressing them again. A linked scene needs fresh permission each time. Startup, game links, shortcuts and saved files cannot grant it.

**Stop** can follow the playback repeat count, toggle on the next matching edge or end when you release the last held key. Under **Offline preview**, choose **Press**, **Release** and **Reset** to test a sequence without touching a keyboard. The simulation uses the same button for every triggered layer. Preview events stay out of saved files. Extended playback choices need lighting backup version 6.

Press and Release sources use the selected USB device. On Windows, the app checks foreground input from that device. A key held on any keyboard at the start can suppress the first press. On macOS, allow Input Monitoring and use a device with readable individual key or button states. Linux needs read access to the selected input device. A matching local X11 device also works for keyboards. A short tap between samples can be missed. Input still reaches the app. Studio keeps no text, pointer movements or action history.

**Toggle layer on selected keys** and ordinary layered **Reactive** use the destination keyboard’s live frames. These older controls use combined keyboard state on Windows and macOS, so the same key on another keyboard can trigger them. Choose a **Press** or **Release** source for device-specific control.

Some Blades report the keyboard and lid effects separately. If only the keyboard effect can be read, the keyboard’s **Quick Effects** stay available. The lid and your saved link preference stay unchanged. In a device report, **Chroma logo effect** identifies the lighting zone and **Lid logo effect** identifies the laptop’s independent lid control.

On a 2023 or 2024 Blade 16 (USB ID `029F` or `02B7`), choose **Static** under **Quick Effect** and confirm the color. The 2023 model includes the lid logo in the review when zones are linked and the logo effect is available. To leave the lid alone, unlink the zones and choose the keyboard backlight. If the same color is already selected, use **Send keyboard color…**. The keyboard acknowledges the temporary color but cannot report it back. Sleep or reconnect can reset it.

To adjust **lift-off distance (LOD)** on the wired Cobra, Basilisk V3 X HyperSpeed receiver or original Viper Mini, choose **Read controls** and open **Calibration**. These experimental settings use relative levels from 1 to 10. Lower levels stop tracking sooner when you lift the mouse. The actual distance depends on the surface. These models have no separate landing adjustment.

- On the **wired Cobra** (`00A3`) or **Basilisk V3 X HyperSpeed** (`00B9`), release the **Lift-off range** slider to choose a new level. Click **Use this level** to choose the displayed value without moving the slider. Confirm the change if prompted. You can also save different levels for named mats. Both sensors store one relative level. **Default** restores automatic tracking.
- On the **original Viper Mini** (`008A`), choose **Add a Surface**, pick a mat preset, set **Lift-off range** and click **Add**. The preset determines which sensor thresholds correspond to levels 1–10. Select a saved mat to adjust its level again.

**Default** turns off calibration and keeps your saved mats. Changes made without a successful sensor read stay in the local profile. Search the device catalog for **LOD** to find other supported connections. The Cobra Pro, Cobra HyperSpeed and Viper Mini Signature Edition use separate Smart Tracking controls.

On mice with both **Smart Tracking** and **Manual Calibration**, switching tabs only changes the view. Under **Smart Tracking**, adjust the distance and choose **Write preview to device** to review it. Under **Manual Calibration**, select a mat and adjust its lift-off level. Where available, **Asymmetric Cut-Off** lets you set a lower landing level. Choose **Default** to return to your saved Smart Tracking distances. Only one mode can be active on the mouse. If a read fails, you can still prepare a preset in your local profile.

On mice with custom surface calibration, open **Calibration**. If the sensor is unavailable, wake the mouse and choose **Read controls**. Return the mouse to **Default** before starting a new measurement. Choose your own mat and name it. Click **Start**, move in a zigzag without lifting the mouse, then click **Finish** if prompted. The app temporarily changes the sensor mode for this step. Keep the mouse connected and wait for the previous settings to be restored before choosing **Save**. Models that offer only tracking distance use the distance controls instead.

Automatic edits require a known lighting zone. To replace an unknown effect, use **… > Device options > Replace mouse lighting** or apply the dock lighting profile and confirm the replacement. Failed reads, malformed data and mismatched zones block that write. Full-profile writes and temporary live effects require a recognized effect. Static settings for Off, Spectrum and Wave accept complete unused color entries. Temporary effects require a restorable live scene. At the default rate, mouse and dock animations leave 75–100 ms after a frame for other work. Faster previews can shorten that pause. UnSynapsed skips missed frames and checks the active profile and zone before each change. Other device commands invalidate cached identity checks.

If the app reports **Lighting changed since the last read** before sending a live edit, it tries to refresh the controls once. Check the current brightness and effect before trying again. The app leaves changes from other controllers in place. If the controls are unavailable, close other lighting software and choose **Read controls**.

- In **Chroma Studio > Quick Effects > Lighting scenes**, select a saved scene or edit a preset. **Sync lighting** lets you stage it for a compatible mouse, dock or both. Review each device separately on its **Lighting** page.
- **Lighting** can turn off V3 or dock lighting when the display goes off or the session is idle. Smart Dimming uses the mouse setting if it can be read and verified. The local fallback responds to movement on any pointing device and restores brightness after three seconds of inactivity. Host effects require the app to remain open. Battery Level, Fire and Tidal approximate the effect using one live color per zone. For sound-reactive colors, see [Audio Meter](#audio-meter). After a disconnect or error, recheck the device.

For Mouse Dock Chroma and Mouse Dock Pro, start **Battery Level** once on the Lighting page. After a successful start, UnSynapsed resumes the live color on the same connection and profile when a compatible mouse reports its charge. Mouse Dock Chroma shows the name, percentage and time since the last reading for a single compatible mouse. The percentage comes from that mouse and cannot establish contact with the dock. Mouse Dock Pro uses the mouse paired to that dock. **Stop live effect** cancels automatic playback. The dock can show its own effect until the app starts.
- The lighting rules use Windows session status, macOS CoreGraphics, local X11 extensions or [Wayland output and idle notifications](#display-and-idle-rules-on-wayland). The app does not store pointer activity.
- **Calibration** on the V3 and wired or receiver V2 offers low, medium or high tracking, or asymmetric lift-off (2–26) and landing (1–25). Dragging one past the other moves both. On the V2, read controls and load the saved value to review a migrated profile. Switching to asymmetric tracking requires a readable prior sensor configuration. The calibration confirmation checks the original sensor value before writing and verifies the result. These commands are experimental and can persist. A full V3 profile applies calibration only when the profile includes it. The confirmation lists this change.
- **Performance → Sensitivity** on the Naga V3 Pro and the wired or receiver Naga V2 Pro supports one to five stages. Turn on **Sensitivity Stages** and use **+ Add stage** to copy the active stage. Click a number to select it. Hover a row for **−** or **Enable X-Y**. Disabling X-Y copies X to Y. Turning off stages keeps the active DPI and remembers the other stages in the editor. Save the profile to keep them across restarts.
- The V3 Pro uses a segmented 100 to 50,000 DPI scale with single-DPI adjustment. The V2 Pro uses a linear 100 to 30,000 scale in steps of 50. In the V2 editor, **DPI** and **DPI stages** are separate device settings. After reading controls, finish a DPI stage edit to send the stage table.
- **Performance > Mouse Properties** shows the desktop’s pointer speed, natural scrolling and acceleration profile where available. On Wayland, GNOME reports desktop defaults. KDE Plasma and Sway can report settings for the selected USB mouse or receiver. If more than one pointer matches, the app leaves those values out. These read-only values are separate from the DPI saved on the mouse.
- **Performance → Sensitivity Matcher** accepts a known DPI or compares two drags over the same measured distance. Pointer acceleration and movement speed affect this estimate. Choosing a match updates the active DPI stage.

<a id="gamer-room"></a>

### Chroma Studio

Open the **Studio** tab in the top bar, or **Chroma Studio** under Modules on the dashboard, for **Studio**, **Quick Effects** or **Ambient**. Quick Effects keeps its own temporary draft. You can stop live sessions from any of these three views. Unsaved **Studio** changes are kept when you quit. They reopen next time without starting playback. Saving, copying or discarding the timeline clears its recovery draft.

In **Quick Effects**, pick an effect and choose **Play** on one device or **Play in sync** for all compatible devices. The device card shows the running effect until you play a different one or stop it. An effect is dimmed if none of the checked devices can play it. A verified LED layout lets Studio render Wave, Dual breathing, Fire, Tidal and, where supported, Audio Meter while the app runs. Reactive uses the device’s own effect when available or follows key presses on supported per-key layouts. Battery Level needs a compatible live battery source.

**Speed** changes how quickly Spectrum, Dual breathing and Fire animate. **Frame rate** sets the target for software playback independently of speed. Leave **Speed** at **Default** and **Frame rate** at **Auto** to use the device effect where available. With a verified layout, Studio can render these effects at up to 30 fps. Transfer time and other active effects can lower the actual rate.

For active matrix transfers, check the [submitted frame rate](#trace-lighting-playback) alongside the live controls. Direct USB Quick Effects can read the full profile identity early to spread periodic checks across frames. The app still checks the slot and mode before each frame and verifies the layout and lighting owner together. Shared sessions, receivers and devices with special transfer sequences can take longer.

Use **Lighting scenes** to edit a saved scene. Saved scenes remember playback settings. Custom timing and sensitivity require UnSynapsed to stay open. To stage lighting in a device profile, go to **Sync lighting** and reset any custom playback settings in the draft first. This leaves the saved scene unchanged. **Quick Effects** returns to your temporary draft.

Manage **Startup lighting** under **Settings > Lighting**. Add and open **Wi-Fi lights** under **Devices & Modules**. Existing app shortcuts still open the corresponding controls.

#### Audio Meter

1. Open **Settings > Lighting** and choose **Refresh outputs**. Select the **Playback output** used by your player or game. Use an unshared output. Other apps and users playing through it can influence the lights.
2. Select a layout. **Peak level** uses a single level for the whole device. **Spectrum on each device** places 32 frequency bands from low on the left to high on the right. **Spectrum across Studio** spreads them over a group of Studio layers using their positions, sizes and rotations in **Move**. A separate preset or light stream uses its own width.
3. If you want a paired Aether or Hue Entertainment stream to use these colors, check **Share colors with Aether and Hue lights** for this run. This sends only lighting colors to streams you start separately. It never discovers, pairs or takes over a light.
4. Choose **Start Audio Meter** and play some audio within 30 seconds. Check the bars. If there is no signal, check the selected output, playback volume and system permissions. Then start an Audio Meter effect or play a Studio timeline with an Audio Meter layer. Restart an existing effect to use the new source.
5. Use **Stop Audio Meter** in Settings or the square Stop control in the window header. Hiding or minimizing the window, changing device workspace, locking the desktop, losing the selected output or five seconds of silence after playback starts ends this run. Dependent effects stop and try to restore lighting they still own. Start again manually to resume.

The monitor analyzes playback locally. It does not open a microphone, save sound, change the default output or enable game lighting. A compatible active output mix can also supply the levels. The meter stays on the chosen output if the system default changes. The monitor and sharing approval are never saved with an effect.

**Energy colors** is a fourth layout. Play at least two seconds of typical audio at your normal volume within the first 30 seconds. Wait for calibration to finish before starting an effect. Quiet passages look blue, sounds near the reference level look turquoise, and stronger passages turn amber. This layout temporarily replaces Audio Meter colors and keeps the layer’s gain, opacity and selection. Stop and restart the meter to recalibrate.

**Possible impact** indicates a sudden increase in level across low and higher frequencies. Music, speech or other playback can also trigger it. This local estimate cannot identify a collision or a track’s mood. The meter alone never starts a haptic effect.

- **Windows** uses shared loopback on an eligible playback endpoint. With no selected monitor, a newly started effect can still use the default Windows output peak. This separate level meter needs no recording stream.
- **macOS 14.2 or later** uses a private playback tap on supported outputs. Allow system audio recording if prompted.
- **Linux** needs a PulseAudio or PipeWire Pulse output with a matching monitor and an active, unlocked desktop session reported by logind.

The keys and wrist rest fill independently. Start at 100% **Sensitivity** and raise it until the loudest passages reach the top. At 800%, a peak of one eighth of full scale can fill the level meter. Lower the setting if the lights stay full. The same range is available under **Gain** on audio layers and **Color boost** on supported devices. Choose **Play** again after editing a running effect.

Lighting exports with audio layer gain above 200% require a reader that supports version 4 of the lighting format. Older builds can lose the extra gain when saving local settings.

### Import Studio lighting

For an individual `.chroma` animation, choose **Chroma animation (.chroma)** in the Studio file dialog. Select a matching layout and review the import. See [game lighting](game-lighting.md#use-your-own-animations) for file limits and event playback.

1. In **Chroma Studio > Studio**, open **•••** next to the timeline name, choose **Import**, then select the original `.ChromaEffects` file. Leave Synapse 3 packs zipped. To review several packs together, drop them on the app or the import window. Each file has its own heading. A batch starts with nothing selected and shares the 16 MiB file and XML limits, with up to 32 files and 256 timelines in all. Studio reads advanced lighting profiles from XML files at the top level of each pack. It also accepts Synapse 4 JSON exports and local `.unsynapsed-lighting` backups.
2. Choose **Review**. Expand the layer count to see groups, effects, devices, opacity and LED counts or zone IDs. Check the warnings for skipped lights and effects. If a scene exceeds 32 layers, Studio separates it by device and splits larger groups into numbered timelines. Each timeline plays separately.
3. Synapse 3 timelines start unchecked. Pick the ones you want or choose **Select all**, then **Import selected**. Studio skips identical copies and gives different timelines with the same name unique names. Import saves your choices locally without starting playback or changing the hardware.

Review checks each named device against the editor's current inventory. A disconnected device, unavailable lighting control or mismatched layout leaves the timeline unchecked. An offline-only warning can also appear on a whole-device layer with no drawing. To keep the timeline for editing, check it explicitly. Studio preserves its original targets and checks them again before playback.

**Offline preview only** lets you edit and save a compatible Synapse 3 or 4 layout locally. Examples include the Mamba TE, Naga Hex V2, Naga Chroma, Firefly Hard Edition, BlackWidow Chroma family, Blade Stealth 13 Base, Blade 16 and Blade 18. The editor also has drawings for selected Nari and Kraken headsets, Mako speakers and the Head Cushion Chroma. A drawing can show one shared backlight or several selectable lights. The lighting controls on a device page have separate requirements.

An offline warning with a layout number applies to that drawing. For example, Japanese layout 12 on the Ornata V2 keeps separate selections for Media 4 and Yen. You can edit both keys offline. The [hardware map](keyboard-lighting.md) assigns them the same LED, so choose a whole-backlight effect from the device page to change the lights.

For selected older models, [send one picture from Studio](#send-one-picture-from-studio) on the device page. Check the [edition and layout exceptions](catalog-audit.md#studio-import-and-offline-layouts) if a device is skipped. The editor leaves an unknown layout out of the import instead of expanding its selection to the whole device.

Studio can also import the US drawing for Reclusa X Mini 65% when the file specifies layout 1. On Barracuda X Chroma, each of the six selectable points represents matching lights on both earcups. These drawings are for local preview. Each device's physical LED definition identifies a different model.

On upgrade, an older linked timeline keeps the lights it could already play. If that timeline also contained an offline DeathAdder Elite, Kitsune or USB headset layer, look for a numbered copy with the new light. Review it before updating the link.

Timelines with only offline previews stay out of automatic playback. If an edit would remove the last playable layer from a linked timeline, use **Save as copy** to keep the original links.

Before switching back to 0.4.0, export a lighting backup in the current version. Version 0.4.0 preserves scenes with offline LED selections in desktop settings, but can only show the supported layers of linked scenes. If removing a new keyboard layout would leave a background effect playing across the same keyboard, the older version keeps the linked name inactive. Its exports omit the hidden content. When you reopen this version, unchanged scenes return in full. If you edited the supported layers or reused a name in 0.4.0, your changes stay in place and the complete original returns as a numbered copy without links.

Newer LED selections, including Kitsune and the Chroma HDK, also stay in a separate part of desktop settings. If an older version cannot display any active layer in a linked scene, it keeps the name with a transparent layer that addresses no lights. Open the current version to edit or export the full scene.

Use **Play preview** to check timing, direction and transparent colors before playing a scene on supported hardware. On disconnected devices with whole-zone lighting, Studio shows a swatch for each matching zone. A device drawing appears when the zone layouts share the same geometry. Audio Meter previews use simulated levels. For live playback, [choose an output](#audio-meter).

Studio keeps quarter turns and maps the animation center to the shared canvas when the file includes usable positions. In Synapse 3, the first region sets the direction and center of the whole Wheel layer. If Studio cannot place a center, use **Set center** on the device’s LED canvas. Check the dimensions in **Move** when the file provided only device positions. Studio estimates missing sizes from its local drawings.

Several drawings of the same model can have different positions and rotations in **Move**. Look for a number after the device name. The layers still combine on one lighting output for that model. Ambient capture uses the primary drawing.

Timelines can run up to one hour. Studio keeps finite repeats from Synapse 3 and 4 and warns if they would take longer. Timelines or effect periods over five minutes require lighting backup version 6. An older desktop keeps the name of a linked long scene with an empty output.

Check the trigger review for button-driven layers. A missing keyboard source leaves the trigger inactive. Unknown trigger modes and selections without a matching device layout are skipped and shown in the review. Studio never extends a missing selection to all lights.

Synapse 4 JSON keeps Tidal's two colors, split, angle and available center coordinates. Missing split and angle settings use **Split** on and 160°. Speed ranges from 0 to 50. Review lists any speed reset to 10. Travel uses the local canvas scale and random colors use the stored pair. Check motion with **Play preview**.

Studio skips Tidal in Synapse 3 XML and keeps other compatible layers for review. To rebuild it, open the timeline or start a new one and choose **More effects > Tidal**. Select the lights and set the two colors, center and timing using your original scene as a reference.

Keep the file under 16 MiB. For Synapse 3, each XML profile can be up to 4 MiB, with up to 16 MiB of XML in total. Export smaller packs if you have more than 256 files or resulting timelines.

### Send one picture from Studio

For BlackWidow Chroma (`0203`), TE (`0209`), Overwatch (`0211`), X (`0216`) and V2 (`0221`), Mamba TE (`0046`), Naga Hex V2 (`0050`), Naga Chroma (`0053`), Firefly Hard Edition (`0C00`) and Blade Stealth 13 Base (`0239`), you can try a single frame. This experimental feature cannot restore the previous effect. Make a note of your old lighting first and close other RGB controllers.

1. Open **Lighting** on the connected device. Expand **Still picture from Studio** and choose **Open Studio**.
2. Choose the correct model and keyboard layout. Select lights on the drawing, even if you want **All**. Save the timeline. Use effects that can be drawn without battery readings, live input, screen capture or audio.
3. Return to the device and read its controls. Leave each brightness above zero. Under **Still picture from Studio**, choose the timeline and move **Position** to the frame you want.
4. Choose **Review**. Check the whole device in the picture. Unlit cells will be black. **Confirm** sends just that picture. Previewing or saving a timeline sends nothing.

Check the result on the device. A failed transfer can leave a partial picture. After a fresh read, apply a **Quick Effect** to replace it. The picture has no automatic playback, reconnect or game control. See [layout exceptions and verification](catalog-audit.md#reviewed-studio-pictures).

### Play Fire on older Chroma devices

The five BlackWidow variants, three mice and Firefly listed [above](#send-one-picture-from-studio) can play **Fire** while UnSynapsed runs. The Blade Stealth here has only one shared light. Keep a note of your previous effect and close other RGB controllers first.

1. Open the connected device’s **Lighting** page. Read its controls and check that all brightness levels are above zero.
2. Expand **Fire** under **Device controls**, choose **Slow**, **Medium** or **Fast**, then **Review**. Confirm the device and speed to start. You do not need a saved timeline.
3. Use **Stop** to end playback. The device can keep the last frame. Read the controls again and choose a **Quick Effect** to replace it.

These devices cannot report their previous effect. UnSynapsed cannot restore it or check the displayed colors. After a disconnect, sleep or a failed transfer, start again manually. The effect does not run from onboard memory or start with a linked game.

### Edit a Studio effect

In **Chroma Studio > Studio**, select a timeline or start a new one. Use **•••** beside the timeline selector to rename, copy, remove, import or export. Each layer has its own **•••** menu.

- Choose an effect on the left to add a layer. **More effects** includes Gradient, Tidal and Battery Level. **Ambient Awareness** opens the Ambient editor.
- **Effect layers** and **Properties** show or hide the side panels. Drag a divider to resize a panel. Drag the divider above the timeline to adjust preview height. Double-click a divider to reset it. These changes leave the timeline intact.
- Use **Selector** (S), **Pen** (P), **Paint Bucket** (B), **Move** (M) or **Clear Selection** (C). Hover over **?** for shortcuts. Press Esc to leave Move mode.
- Drag the line above the effects to make the list taller or shorter. Double-click it to reset the size.
- Click an effect to add it, or drag it to a place in the layer list, to a device or to the selected lights. To cover the whole desk, drop it on **All devices** beside **Device names**. Dropping it in empty space cancels the drag.
- **Selector** only selects lights. The effect changes when you choose **Only here**, **Add here** or **Turn off here** above the canvas. **Everything** plays it on every light again. A new or pasted effect lands on the selected lights. While **Selector** shows a selection, Delete or Backspace turns the effect off there and Esc drops the selection. Otherwise Delete removes the layer. **All devices** shows approximate relative sizes. Devices without a known size use a generic outline. Some small lights are spread out for easier selection. Click a light or drag over several to select them, or click beside the lights to select the whole device. A selection stays on one device. **Only here** limits the effect to it. Choose **All devices** in the device list to play it everywhere again. Delete does nothing in this view. Double-click a connected device to open it. Devices chosen with **Design offline** in other layers are shown too. Devices placed close together in **Move** overlap. One without a saved place is drawn beside them. Zoom and pan as on a single device. Only **Move** changes where the devices are.
- Select a narrow edge light by clicking its colored strip or the handle just outside it. A small drag inside one button selects that button. Drag across several lights to select them together.
- In **Move**, a dragged device lines up with the edges and centers of other devices, and white lines show where they meet. Hold Alt to place it freely. The arrow keys move the selected device in small steps, or in larger ones with Shift. A mouse centered over a mat moves with it, including when you change X or Y. A green outline identifies the mice moving with the mat. Press Esc while dragging to put a device back.
- In **Move**, select a device and choose **Clockwise** or **Counterclockwise** to turn it 90°. The preview, pointer selection, moving colors, Audio Meter and spatial Ambient follow the orientation. Each light keeps its original device address.
- For a Wheel, Tidal or Ripple layer with an LED selection, use **Set center** and click the device. Enable **Canvas center** to give several layers the same X and Y across the desk, even outside a particular device. Coordinates run from −1000 to 1000 with 0 at the middle. **Recenter** returns to the middle of that device. Lighting backups with rotation or a canvas center require version 5 of the lighting format.
- Use the **Clear Selection** tool to remove the effect from individual lights. Right-click the canvas and choose **Clear Selection** to remove it from the selected lights, or from the whole device if nothing is selected. At least one enabled layer needs a selection to play the scene.
- Right-click the canvas to copy or paste an effect, move a device, restore the effect’s defaults or refresh lighting controls.
- In **Properties**, select a color stop or choose **Color 1** or **Color 2** on a two-color effect. Enter a six-digit hex color such as `#20D060` and choose **Set** or press Enter. **Shade** darkens or lightens that color. Set it to 50 to return to the original shade.
- **+** saves the active color as a swatch. Click a swatch to use it or right-click to remove it. You can save up to eight swatches in your preferences.
- To pick a color from your screen, expand **Ambient preview** in **Properties** and choose **Preview**. Once the image appears, turn on **Eyedropper** and click a pixel. The picker changes the active color. The preview closes when you leave the panel, scroll the image out of view or choose **Stop preview**.

**Save** or Ctrl+S (Command+S on macOS) saves the timeline locally. **Play preview** animates the canvas. **Apply** at the top plays the current edit on every compatible connected device without saving it. Layers started by keys or mouse buttons still need their confirmation under **Devices** first. Turn on **Auto apply** beside it to send each edit as soon as you finish it. Opening a timeline sends nothing. Only the devices connected when you edit are eligible. If you reconnect a device, switch profiles or change receivers, make a new edit or press **Apply**. Edits made while the devices are still changing are sent together afterwards. Auto apply leaves a device alone while a game or a power rule controls its lighting, while **Ambient** runs on it, or if a layer needs confirmation. A device you stopped stays off until you choose **Apply** or **Play**. A device the timeline no longer covers keeps its last effect until you choose **Stop**. Scroll to **Devices** to play live on one device or in sync. **Save and play on all** saves your edits and starts the timeline on all compatible devices shown. Live playback leaves the stored lighting intact. Ambient always needs a separate start.

<a id="ambient-in-gamer-room"></a>

### Ambient in Chroma Studio

Ambient uses the visible colors on a display to light one or more devices while UnSynapsed runs. Open **Chroma Studio > Ambient**. On supported devices, **Lighting > Ambient** also opens that tab. If no devices appear, check **Manage device lighting** in Settings and refresh the connected devices’ lighting controls. UnSynapsed checks the current connection and whether it can restore the previous effect.

1. **Arrange the devices.** In Studio, use **Move** to put each device where it sits on your desk. Drag its lower-right corner to resize its share of the display. **Reset size** restores the default proportions. Moving a device also changes the path of waves and ripples.
2. **Select the devices in Ambient.** With **Map colors to LEDs**, the outer edges of the selected devices span the screen region. A keyboard on the left samples the left side, down to individual keys where supported. A mouse labeled **Zones** on the right uses one average of the right side. **One color** gives all selected devices the same average.
3. **Choose what to sample.** On Windows, macOS and X11, select a **Display**. Use **Refresh** after changing monitors. On Wayland the desktop asks for a monitor when you start. Under **Presets**, choose a region, drag on the diagram or enter the four edges as percentages. For the left half, set the left and top edges to 0%, right to 50% and bottom to 100%. Choose **Preview** to see the selected area without starting the lights. Choose **Stop preview** to close the image.
4. **Set a refresh limit.** Open **Advanced** and move the **Refresh Rate** slider to choose 2 to 30 frames per second (default 5). These are limits. Device checks, transfer time and the capture service can reduce the actual rate. A still desktop needs no repeated writes of the same colors.
5. **Start Ambient.** Review the selected devices first. Opening the editor or loading a scene never starts screen sharing. While running, the diagram shows the LED layout with up to eight representative colors per device before blending. The app keeps only temporary color samples and a small image for an open preview in memory. It saves no screen images.

**Blend** smooths color changes. At 0% colors change immediately. At 100% the smoothing time is 2,000 ms. Under **Advanced**, set the exact smoothing time, brightness, saturation and gamma. **Average tile colors in linear light** gives bright pixels more weight. **Use black for dark areas** applies the black threshold before blending. An underlying effect can still show through.

To combine Ambient with an existing timeline, load it and open **Advanced** and enable **Blend Ambient over this timeline**. Choose a blend mode and opacity. Turn off **Audio Meter** and **Reactive** layers first. Changes to the region, arrangement and color settings take effect on the next start.

**Stop** beside a running session ends it. Closing the window to the tray keeps Ambient running. Use **Stop Ambient** on a supported device page to stop that output. If a game takes over lighting, the idle dimmer turns it off, global brightness reaches zero or the display becomes unavailable, check the device and start Ambient again. After a sharing interruption the lights may keep their last colors.

#### Saving and moving a scene

Choose **Advanced > Include Ambient settings when saving the timeline** to keep the region, mapping, refresh limit, color adjustments and blend settings. The timeline remembers positions and custom sizes. It cannot select devices, choose a display, grant access or start Ambient automatically. Linked games, shortcuts and macros can still play the ordinary timeline.

Lighting backups containing custom sizes or Ambient settings require at least format 2. The newest feature in any included timeline determines the file version. Older builds can open ordinary format 1 backups. Export a copy before editing a scene in an older build. Renaming or editing it there can detach the extra settings. If you use numbered device libraries, each workspace keeps its own Studio scenes and game links. Import the lighting backup and reconnect any game links in the new workspace.

#### Ambient on controller ports

On supported Chroma ARGB controllers, open **Lighting**, select **Ambient** in Quick Effects and check the detected ports. Existing presets keep one average per port. Enable **Map colors to LEDs** to follow the strip lengths, bends and fans. Linked ports share a single layout. When unlinked, each port can use its own region, mapping and frame rate. Check all the listed regions before choosing **Start Ambient**. **Stop live effect** stops the controller. Loading the saved settings does not restart sharing.

### Ambient on Wayland

A preview uses the active screen share if there is one. Otherwise, the desktop asks you to select a monitor for the preview. Ending the last live session also closes any preview using that session. Starting live playback from a preview alone requires a separate share.

The desktop’s sharing dialog selects one monitor for all active Ambient sessions. Each region is relative to that monitor. To switch monitors, stop the last session or controller first. You can also use **Stop** while the desktop picker is open.

By default, the app stops sharing when the desktop reports idle and asks for a monitor again on the next start. **Stop Ambient when the desktop is idle** controls idle behavior for the next session. A reported lock, sleep or session loss ends capture even if idle stopping is off. Start Ambient again after unlocking or waking.

**Remember this display on Wayland** is optional. On a compatible portal (ScreenCast version 4 or later), the desktop may provide a single-use permission for the next explicit start. UnSynapsed replaces it when the portal issues a new one. If it expires, the picker can reappear. Uncheck the option to forget the choice locally. Use **Stop** to end current sharing. Your desktop’s own screen-sharing permissions are managed separately.

After you approve a monitor, UnSynapsed waits up to 15 seconds for the portal to open its PipeWire connection. You can cancel while it waits. If the portal times out, stop the preview or effect and check that screen sharing works in another app on the same desktop. Once sharing works, start Ambient again. UnSynapsed does not retry a refused request or switch to another capture method.

Wayland capture needs a local session with logind, a desktop portal supporting ScreenCast and PipeWire 0.3.50 or later with CPU-readable video buffers. Restart UnSynapsed after installing PipeWire. When a compositor stops producing frames between updates, the app can request a final frame. If the compositor ignores that request, the colors may lag until the next desktop change. X11 uses its own local capture path.

### Display and idle lighting

Open **Lighting → Switch Off Lighting**. On Monitor Stand Chroma, use **Customize → Switch Off Lighting**. Choose **When display is turned off** or set an idle time where available. A keypress or pointer movement resets the idle timer. If the display is still off, that rule keeps the lights dark. The desktop must report the selected condition. Use **Start saved rules** to apply all the choices in a profile. **Stop rules** ends them on this device.

If you combine a sleep rule with display or idle lighting, UnSynapsed waits up to 15 seconds for missing desktop readings. It then uses the readings it has and keeps the sleep rule active. On wake, a zone that has already returned to its original brightness needs no brightness change. If the mouse stays dark, copy its device report before adjusting brightness. On a paired Mouse Dock V2 Pro, the report shows the current sleep and display rules for both devices and the last available check before suspend.

Some models can only dim colors that UnSynapsed is already playing. Start a live effect first on a Kitsune in PC mode, a Nommo V2 or V2 Pro over USB, the Kraken V4 Pro control hub, or a wired Kraken V4 X Sensa HD Haptics, Kraken Kitty V3, Hammerhead V3 Chroma or Mako X. Then enable the display or idle rule. Stored brightness stays unchanged. Ending or replacing the effect, disconnecting or losing control ends the rule. Start Ambient again after waking if capture stopped.

On **Kraken Ultimate** and **Kraken Kitty V2**, choose a lit **Static** or **Breathing** effect first. On **Kraken V3 Pro**, connect either the USB cable or the receiver and choose a lit preset. A custom frame from another controller cannot be restored. The rule uses a temporary effect. Editing headset lighting ends the rule. If you disconnect the headset before it wakes, check its lighting after reconnecting.

For the original **Kraken Kitty Edition**, choose **Kraken Kitty Edition (Chroma Control)**. Check the device before enabling the rule. The audio connection has a separate profile. For **Kraken V4 Pro**, use the receiver’s lighting controls.

Where the app cannot safely restore lighting, the card explains why automatic dimming is unavailable. A working brightness slider alone does not guarantee that the app can make a temporary change.

### Windows and macOS sleep lighting

On supported devices, open **Lighting → Switch Off Lighting**. When desktop power notifications are available, Windows offers **Sleep or Shutdown** and macOS offers **Sleep**. These experimental rules are off by default. Keep UnSynapsed running so it can respond to system notifications.

UnSynapsed tries to switch off live lighting when the system signals sleep or, on Windows, shutdown. Windows can finish shutting down before the device responds. After waking, check the brightness if the device disconnected, you changed profiles or another rule or controller adjusted the level.

If a queued lighting change would interrupt a sleep rule, UnSynapsed asks you to try again after waking the computer. You can still stop the rule or turn off lighting management.

For a Naga V3 Pro paired to a Mouse Dock V2 Pro, enable **Sleep or Shutdown** on both the mouse and the dock to dim both. The display rule works independently while the PC stays awake. When the mouse confirms contact or charging, UnSynapsed rechecks that status before requesting **Off** for mouse effects that still match the profile and can be restored exactly. On wake it checks the active slot, effect and brightness before restoring them. These changes use live settings only.

If the mouse stays green, wake the PC, open help on the mouse page and choose **Copy device report**. **Sleep rules now** shows which sleep rules are active for the mouse and dock when you copy the report. **Mouse before suspend** shows how many zones reported zero brightness and how many effect changes the mouse confirmed just before sleep.

If the report says **final brightness unconfirmed**, at least one zone failed the last brightness check. **Suspend check** says when there is no verified reading for the same USB connection, pairing and profile. If the receiver is still waking up, copy the report again once it recognizes the mouse. The [charge indicator](https://www.razer.com/gaming-mice-accessories/razer-mouse-dock-v2-pro) can still light up after the host stops communicating over USB.

### Display and idle rules on Wayland

**When display is turned off** turns the lighting off once every active display is asleep. Waking one display restores the lighting unless another rule still applies. UnSynapsed reads the compositor’s output power state or Umbriel’s local output list. Where neither is available, it checks for connected Linux DRM outputs whose names match the desktop. Missing or ambiguous information can leave this option unavailable.

**When idle** uses Wayland idle notifications. It starts counting when the rule starts, respects the desktop’s idle inhibitors and resets after input. This works independently of display power. Neither rule requires screen sharing, root access or a new driver.

### Linux sleep and shutdown

Open a supported device’s **Lighting → Switch Off Lighting** card and enable **Sleep or Shutdown**. Leave UnSynapsed running. On Linux systems with logind, the app asks for a short delay to turn off live lighting before sleep or shutdown. It skips this step during receiver pairing. When you wake the computer or cancel shutdown, brightness returns unless another rule still dims the device or another controller changed the level. This setting is off by default and leaves onboard profiles unchanged.

If a charging mouse has already gone dark with the display, UnSynapsed checks its live brightness again before sleep. If the charger has restored the original brightness, the sleep rule can turn it back down. If the level changes again during that check, the app reports the last reading without repeating the change. Once the USB connection suspends, the device firmware controls any charging lights.

If a queued change would interrupt a sleep rule, UnSynapsed reports it so you can try again after wake. A brightness shortcut can still change other outputs, and reconnect can apply unrelated settings. You can still stop the rule or turn off lighting management.

The dedicated mouse and dock editors remember confirmed changes separately on this computer. In editors with **Start saved rules**, reconnect the device and read its controls before starting rules edited offline. Use **Stop rules** to stop those rules for that device. Devices that disconnect during sleep use the usual [reconnect checks](#what-happens-on-reconnect).

### Game lighting

1. Open **Settings > Lighting**. Leave **Manage device lighting** on for the app and the desired devices. Under **Chroma**, enable **Allow Chroma game lighting**. The option starts off. Close other Chroma servers first.
2. Launch a game that supports a [local lighting connection](game-lighting.md). Keep UnSynapsed running, including in the tray. Settings shows connected apps and the device types receiving colors.
3. Exit the game or turn off **Allow Chroma game lighting** to resume your previous lighting where the device permits it. A stalled game session expires after 15 seconds without a valid request. If another controller has changed a zone, UnSynapsed leaves that change alone.

Ambient screen lighting works without **Allow Chroma game lighting**. If Windows denies access to local port 54235 (error 10013), close other Chroma servers and check whether Windows has reserved the port. Turn game lighting off and back on to retry. Leave it off if you only use Ambient.

Use **Pause**, **Priority** or **Allowed devices** to manage each app. User priority comes first, followed by reported focus, game category and registration order. Editing lighting yourself takes that device back from the current game. Automatic brightness rules can also take precedence.

Support depends on a live lighting route for each device. Keyboard, mouse, headset, mouse mat, keypad and Chroma Link effects use the available LEDs or zones. A connected game can send colors even if no device can display them. Game colors never go into onboard profiles. The lighting service sends games no keyboard or mouse input. [Reactive game lighting](game-lighting.md#try-reactive-lighting-in-the-foreground) checks only the controls you approve for that run, while **Settings > Lighting** has focus.

The [game lighting guide](game-lighting.md) covers REST, WebSocket, optional TLS, the developer kit and games that require Razer’s signed runtime. Under **Chroma animations**, [create, import and edit animations](game-lighting.md#use-your-own-animations) and assign event names for compatible games. Active Hue Entertainment, supported Wi-Fi streams and the Seiren Emote display can follow Chroma Link when you opt in.

### Windows Dynamic Lighting

1. Connect the device directly over USB or its own compatible receiver. In **Settings > Lighting**, keep **Manage device lighting** enabled globally and for the device. Under **Windows Dynamic Lighting**, choose **Refresh** and match the device name, connection and USB product ID.
2. On the device’s **Lighting** page or under **Device lighting**, choose **Dynamic Lighting**. UnSynapsed stops that device’s live effects and dimming rules and checks that the device released control. Other devices can stay with UnSynapsed.
3. Select **Windows Dynamic Lighting settings**. In Windows 11, enable **Use Dynamic Lighting on my devices** and choose your effects. [Microsoft’s guide](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/lighting-dynamic-lamparray) explains how foreground apps and background controllers share control.

Choose **UnSynapsed** to edit effects in the app again. If the controller could not be verified, reconnect and choose **Refresh** before retrying. While Windows controls the device, UnSynapsed also pauses Chroma game lighting and blocks saves that would replace its lighting. You can still save profiles without lighting changes.

If the controller cannot be verified over wireless, wake the device and refresh. For a direct receiver, run `UnSynapsed --read-controls 00AB` with the receiver’s own USB product ID (here, the original Basilisk V3 Pro). Include the build shown on the first line and the **Lighting controller** line when reporting a problem. The latter distinguishes a missing LampArray, ambiguous USB interfaces and an unverified controller. A missing LampArray by itself is normal on older firmware. Some mouse receivers expose two LampArray interfaces. UnSynapsed checks that both belong to the same USB connection and that the mouse reports the same owner twice. A second device, a reconnect during the check or conflicting replies can prevent a handoff.

The switch appears only on supported Windows builds when the connection exposes a USB HID LampArray and a verified, reversible controller setting. Support can differ between a cable and a receiver. For example, the Kraken V4 Pro checks the headset over its cable or OLED hub. This setting does not control the hub’s screen. The wired Kraken V4 X, Kraken V4 X Sensa HD Haptics, Kraken Kitty V3 and Kitsune each use their own control connection. Bluetooth, paired receiver children and devices with no verified handoff do not get a switch. The portable executable does not register itself as a Windows background lighting controller.

**Kraken V4** (`056B` USB, `056C` receiver), **Barracuda X Chroma** (`0574` receiver) and **Kraken Kitty V3 Pro** (`0587` USB, `0588` receiver) have a **Windows Dynamic Lighting settings** link on supported Windows builds. If Windows lists your device, choose the effects there. UnSynapsed cannot verify the current controller on these connections, so it leaves ownership unchanged. The link does not confirm that your firmware exposes a LampArray.

### Wallpaper Engine

[Wallpaper Engine’s iCUE & Chroma SDK plugin](https://help.wallpaperengine.io/en/functionality/rgb.html) uses the vendor software. For its synchronized Corsair and Razer effects, keep iCUE and the required Razer Chroma Connect setup. Turn off **Settings > Lighting > Device lighting > Manage device lighting** to avoid competing for control. **Allow Chroma game lighting** supports compatible local clients and cannot replace that plugin’s SDKs.

On supported devices, [Ambient in Chroma Studio](#ambient-in-chroma-studio) can follow visible areas of the selected Windows display. This includes any windows covering the wallpaper. Ambient does not receive Wallpaper Engine’s LED effects or synchronize Corsair devices.

### Desktop preferences

In **Settings > General > Notifications**, turn on **Show desktop notifications** and choose the events you want. Each numbered device saves its own choices. Confirmed profile, lighting scene, DPI and battery changes can appear while another editor is open or the window is hidden. A numbered device includes its number in the title. Rapid changes from the same control are grouped. Low battery alerts use a 10% threshold. The first reading after a connection establishes the starting level.

Notifications require a system tray. Windows and Linux use system notices. macOS displays a short menu bar message. While recording or using the focused window, ordinary notices are discarded. Audio recovery remains available in the app. **Show status messages in UnSynapsed** controls the in-app status area separately.

In **Settings > Lighting**, choose which connections UnSynapsed can control.

- To give one USB device or receiver to another RGB app, clear **Manage device lighting** on its row under **Devices**. Devices sharing a receiver share this choice. Two units with the same name on separate USB connections have separate choices.
- To pause managed lighting on USB and Bluetooth devices, clear **Manage device lighting** under **Device lighting**. This also turns off **Allow Chroma game lighting** and clears Wi-Fi shortcut selections. UnSynapsed keeps your individual USB choices. You can still control Wi-Fi lights and Philips Hue directly.
- To end just one live Studio output, choose **Stop** on its row. Other outputs keep playing.

Pausing lighting stops UnSynapsed from sending effects, automatic brightness changes and lighting shortcuts to the affected connection. It waits for its live players to stop and restores the verified previous native effect when safe. If another controller has taken over, it leaves that controller alone. UnSynapsed reports any effect it could not restore. The preference is saved locally for the connection. Check it again if you move the device to another USB port or receiver. If saving fails, the pause still applies until exit. Choose **Retry save** to keep it across restarts.

You can still edit other settings individually. Onboard saves that include lighting require turning management back on. Switching onboard slots can still recall colors stored by the firmware. UnSynapsed keeps its device connection for other controls. If the RGB app needs exclusive access, exit UnSynapsed.

When you quit the app, including from the tray, UnSynapsed waits up to 10 seconds for lighting to stop and the devices to confirm restoration. If restoration fails, choose **Cancel** to stay in the app or **Exit anyway** to quit. If restoration fails during an update, the restart is canceled. Retry the update after checking the device. Your saved lighting and startup preferences are kept. Closing the window to the tray leaves playback running.

When Windows confirms a system shutdown or restart, active lighting workers share up to 1.5 seconds to release verified effects. A keyboard with shutdown darkening enabled can restore its native effect at zero brightness. A busy device, a disconnected cable, another controller, a forced shutdown or a crash can prevent restoration. Use **Exit** from the tray before restarting if you need time to verify the result.

For catalog devices that expose a verified native effect list, **Reset Lighting** in the device row is an explicit recovery action, including when management is paused. Close other RGB apps first. Reset stops software playback on that connection, selects supported native Static lighting and verifies the live readback. It does not change saved profiles, brightness, polling or other device settings.

Use **Settings > General** for sign-in launch, tray startup, language and notices. Sign-in launch defaults to off and applies to the current account and executable. Turn it off before moving the executable. If a tray is unavailable, the window stays open.

**Devices** includes connection diagnostics, device permissions and manual firmware checks. **Audio** opens [system audio and virtual 7.1](system-audio.md). **Profiles** contains profile management, migration and portable backup. **Integrations** contains the optional read-only Local API. **About** includes the license, credits, app updates and changelog.

**App Shortcuts** assigns Ctrl+1 through Ctrl+9 (Command on macOS) to pages. If a favorite is unavailable, its name stays assigned. These shortcuts work in the active window. They pause while a control has focus, a menu or dialog is open or you are recording. Click an empty area to release keyboard focus.

| Action | Windows and Linux | macOS |
| --- | --- | --- |
| Previous or next tab | Ctrl+Page Up / Page Down | Command+Page Up / Page Down |
| Move tab left or right | Ctrl+Shift+Page Up / Page Down | Command+Shift+Page Up / Page Down |
| Close tab | Ctrl+W | Command+W |
| Reopen most recently closed available tab | Ctrl+Shift+T | Command+Shift+T |
| Back or forward in page history | Alt+Left / Right | Option+Left / Right |
| Refresh the current page | F5 | F5 |

The mouse's back and forward buttons also move through page history, even when keyboard navigation is off. F5 follows the keyboard navigation setting and pauses during a drag.

Ctrl+Tab and Ctrl+Shift+Tab also cycle through tabs. The window remembers tab order and closures between launches. Back and forward history stays in this session. It follows the exact numbered editor, device connection and subpage you used, so reconnecting a device can make an old entry unavailable.

Global shortcuts are configured separately and can run while the window is hidden. Back up `desktop.json` with your library to keep preferences, shortcuts and lighting scenes. If this version can’t read a saved scene, shortcut or other item, the rest still loads. The item stays in the file. A later version brings lighting back once it can read it. Set up shortcuts, game rules and other permissions again yourself.

In the global shortcut editor, open the action list and type part of a device, profile or action name. Built-in action labels also match in English. Filtering keeps the current assignment until you choose another action and save.

To switch a profile or lighting from a laptop keyboard or a Stream Deck, open **App Shortcuts → Global shortcuts → Add shortcut**. Choose an unused combination such as Ctrl+Shift+F10 and select an available onboard profile, lighting scene or brightness action. For a profile, **Switch lighting** lets the same shortcut change the scene too. Save it, then set a Stream Deck **Hotkey** to that same combination. On Wayland, use the desktop portal for this combination. Keep UnSynapsed running.

After wake or a reconnect, wait for the intended device and active profile to appear before using a brightness shortcut or dial. A pending change can be skipped if the connection, receiver pairing or profile changes. When a device reports a new profile ID in the same slot, that profile won't inherit the previous profile's toggle level. Check the current brightness before using the shortcut again.

With a compatible Blade 16 and a powered Laptop Cooling Pad, [check and enable pad shortcuts](cooling.md#cycling-pad-modes-from-a-blade) to cycle the six ordinary fan modes from a keyboard.

To include Aether lights, start override and color lighting on each lamp first. Edit a global **All compatible devices**, cycle lighting or global brightness shortcut. Under **Wi-Fi lights**, check the individual lights you want to follow it. Review the scene and available outputs, then choose **Save**. A button, dial or headset stand using that same shortcut will also include those lights. The choice lasts only for the current override. Editing the shortcut or its Studio timeline clears it. For a cycle, review the lights again after any timeline change. Turning off **Manage device lighting** globally clears the choices too.

Only Studio timelines with compatible active layers set to **All devices** can start on Wi-Fi lights. The lamps join the same clock as the desktop outputs. Global brightness adjusts the live effect on a selected lamp while it is streaming. The lamp’s own brightness and saved settings stay unchanged. Busy lights and lights using Ambient or Chroma Link are skipped. Check the shortcut row for details. A shortcut never opens a Wi-Fi connection or starts sharing the screen with a lamp.

### Launching a program from a button

Choose **Launch Program → Browse…**, select the application, then choose **Use target**. On Windows you can select a local `.exe` or a `.lnk` shortcut to one without arguments. Review the executable path before saving. Changing the shortcut later does not change the approved target.

Keep UnSynapsed running. If you see **Save locally**, the physical button stays unchanged. Select the active profile and read the button to enable **Save**, or review the trigger assignment under **Onboard profiles**. If the application binary changes, approve it again. Imported launch actions never run automatically.

Separate presses can start applications while an earlier target is still being verified. If too many requests arrive at once, UnSynapsed shows a warning and discards the excess. Press the shortcut again once the checks finish.

Global launch shortcuts work on Windows, macOS and Linux. On Wayland, use the desktop’s Global Shortcuts portal or [select one USB shortcut source](#wayland-shortcut-source). [Playback](#play-in-unsynapsed) also needs input permission and a function key without modifiers.

## Privacy and files

The optional [local API](local-api.md) lets a client on this computer read cached device information. It starts disabled. If you enable it in the main workspace, keep the access token private. A failed settings save can leave the previous configuration on disk. Check the status and retry the save before restarting.

UnSynapsed has no telemetry, account, automatic update checks, cloud sync or web view. It uses local system fonts with a bundled fallback and local HID interfaces. Manual app update checks and approved downloads contact GitHub. Manual firmware checks contact Razer. Device configuration works offline.

Enabling [game lighting](game-lighting.md#local-endpoints-for-developers) starts local REST on port 54235, a temporary loopback port per REST registration and a WebSocket listener on port 13337 when available. Optional TLS adds HTTPS on 54236 and secure WebSocket on 13339. Both WebSocket ports can serve clients together. Programs on this computer can send lighting requests without a password. App names come from clients. LAN access is unavailable. Browser access requires an explicitly allowed HTTPS origin and TLS. Turn off game lighting to close these ports and clear the sessions.

Bluetooth and LAN discovery require an explicit action. Hue uses an authenticated local bridge session on TCP port 443. Entertainment streaming also uses DTLS on UDP port 2100. The Wi-Fi dialog has no automatic discovery or reconnection. Explicit discovery uses mDNS for `_wled._tcp.local.` and commands use TCP port 10003. The Key Light's isolated setup address `128.168.1.1` is only used with a matching /24 setup interface, a bound socket and a one-hop limit. Device identifiers are self-reported. The passphrase field clears its undo history and the app clears its passphrase buffer. This cannot guarantee erasure of temporary OS or input-method copies. The local `lights.json` contains the product number, hardware address, IPv4 address and optional private label of each added light. Building from source normally downloads Rust dependencies once. A built executable needs no internet connection. The app does not configure the operating system firewall.

Macro recordings and exports can contain sensitive keystrokes. In **This window**, Escape or a focus change stops the take. Linked-game recording requires you to arm a specific game, choose up to 16 keys, then press the recording shortcut in that game. It includes mouse buttons and, if enabled, the wheel. Switching away ends the take. Keep your profile library, recordings and exports private.

Smart polling checks the foreground process or app name when enabled. It does not keep a history of window titles.

For the mouse diagram, UnSynapsed remembers previously read slot names in `<model-key>.labels.json` beside the library. Synapse can change slot IDs when rewriting events. If an old assignment still references a missing ID, the editor displays the historical label only when exactly one current onboard macro has that name. The drawer warns about stale references. Select the current onboard copy and verify playback before relying on the assignment. Historical labels never authorize a hardware write.

New installations store profiles and drafts in `UnSynapsed/library.json` under the platform’s local configuration directory. Existing libraries in that folder keep their original filenames. Find the folder under **Settings > Profiles > Local storage** and back it up before moving the installation. On Wayland, keep the private `.ambient-portal` file out of shared backups and transfers. It can contain a permission for the next screen share. Profile and lighting exports already exclude it.

### Separate device libraries

When matching devices first get separate editors, each starts with a copy of the main library. Changes to profiles and macros then stay with that copy. Onboard slot records and local playback permissions start fresh. The remaining device keeps its copy when you unplug the other one. The numbered Linux Raptor cards use the existing shared profile library.

**Desktop mappings can affect every keyboard or mouse that sends the same key or button.** With two numbered copies, select the card or tray entry for the library you want to use. Switching libraries stops the previous desktop mappings and releases held inputs. Stop any recording before you switch. Hardware profiles keep working independently.

If only one previously numbered USB device returns, an approved Linked Games mapping can resume automatically when its device, program and settings still match and there is no competing input or shortcut. If several devices could match, select the intended library yourself.

Back up the entire `UnSynapsed` folder, including `devices/`. Keep backups private. If you enabled the [local API](local-api.md) in Settings, `desktop.json` can contain its plain-text token. Restoring that file can enable the API again. Check the setting after restoring a backup.

Each separate library uses a folder derived from the product ID and a hash of the operating system’s connection identity. The number on the tab can change between launches.

To recover macro drafts, drop a saved library JSON file onto the macro editor. Macros with the same name and different actions get a numbered suffix. Import never writes to hardware. Keep device dumps and personal macros private.

## Building

Run these commands from the repository root.

Use the Rust version pinned in [CI](../.github/workflows/ci.yml). Cargo creates the ignored `target/` directory in the checkout by default.

```sh
cargo build --locked --release
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

The `unsynapsed` package builds `UnSynapsed.exe` on Windows and `UnSynapsed` on Linux and macOS. Look under `target/release/`. Once all dependencies for your platform are cached, add `--offline` to Cargo commands.

The app uses five internal crates. The engine depends on the base crate. The importer, Wi-Fi and runtime crates share those two layers and can be tested independently.

| Cargo package (`-p`) | Contents |
| --- | --- |
| [`unsynapsed-base`](../crates/base/src/lib.rs) | Operating system services with no device knowledge |
| [`unsynapsed-engine`](../crates/engine/src/lib.rs) | Device protocols, profiles, lighting and the simulator |
| [`unsynapsed-import`](../crates/import/src/lib.rs) | Synapse profiles, installed macro libraries and [exported files](#supported-macro-sources) |
| [`unsynapsed-wifi`](../crates/wifi/src/lib.rs) | Wi-Fi and Hue lights |
| [`unsynapsed-runtime`](../crates/runtime/src/lib.rs) | Device worker and live game key handling |
| [`unsynapsed`](../src/main.rs) | Interface, translations, tray, updates and command line |

For example, run `cargo test --locked -p unsynapsed-wifi` while editing Wi-Fi support. Cargo may build dependencies on the first run. Changes to shared code can still rebuild all the crates that use it. Run the full checks before opening a pull request.

Use a normal `cargo build` or `cargo run` to launch the app. Building every target together can enable the test simulator. A build with simulated hardware refuses to start.

- **Windows** uses the MSVC toolchain and HIDAPI. The portable executable runs without an installer.
- **macOS** uses the native IOKit HID interface. Build with Xcode Command Line Tools on the Mac. Device permissions may be required. The optional fullscreen detector reads the frontmost app and window through macOS Accessibility. Grant UnSynapsed access under **System Settings → Privacy & Security → Accessibility** to use it. Without that permission the detector reports that it is unavailable.
- **Linux** uses hidraw and a desktop with OpenGL. Install a C compiler and standard system development tools. The app runs on X11 and Wayland. On Wayland, automatic fullscreen detection depends on the compositor or an optional [desktop helper](../integrations/wayland/README.md).

### macOS device access

Start UnSynapsed as your normal user, without `sudo`. Open **Settings > Devices > macOS permissions** in UnSynapsed. Request only the access needed for the feature you use.

- **Request Input Monitoring…** asks macOS to allow reading input. [Input Monitoring](https://support.apple.com/guide/mac-help/control-access-to-input-monitoring-on-mac-mchl4cedafb6/mac) can expose keystrokes in other apps.
- **Request Accessibility…** asks macOS to allow sending local shortcuts. [Accessibility](https://support.apple.com/guide/mac-help/allow-accessibility-apps-to-access-your-mac-mh43185/mac) can let an app control other apps. Lighting does not require this permission.

Check which app macOS names before granting either permission. UnSynapsed shows its bundle path when available. For a standalone executable it looks for a parent app such as Terminal. This is a hint only. Check the name in the macOS prompt and approve only an app you trust. Granting Terminal access can also allow other commands run there to use that permission.

If no prompt appears, check the corresponding list in **System Settings → Privacy & Security**. **Check again** reads the current permissions without asking for access. Focused game input needs Accessibility for both window identification and sending events. Quit UnSynapsed completely and reopen it after changes. A copied profile carries no macOS permission.

For a saved Tartarus assignment, choose **Customize → Local playback → Retry playback**. Replacing a keypad key requires exclusive access to the keypad inputs. macOS can refuse this even with Input Monitoring enabled. If the error says exclusive access was refused, the assignment stays saved and the original controls remain active. UnSynapsed stops replacement to avoid sending both actions.

UnSynapsed rechecks access while a keypad or wheel is held exclusively. Revoking a previously available input or posting permission ends that session. Wheel replacement verifies that unassigned directions can still be forwarded before taking exclusive control.

For a busy device, close other device controllers and reconnect it. Check the USB, receiver and Bluetooth entries separately in **Devices & Modules**. The BlackWidow V3 Pro has lighting controls over USB (`1532:025A`) and its receiver (`1532:025C`). For Bluetooth (`1532:025B`), choose **Scan paired Bluetooth**, open the keyboard and use **Read controls** to check the built-in lighting presets. If the problem persists, include the connection ID, macOS version and exact `IOHID` error code in your report.

### macOS temperatures

On Apple Silicon, turn on **Settings > General > Notifications > Show CPU and GPU temperatures in the menu bar** to keep reading temperatures while the window is hidden. This setting is off by default. The menu bar refreshes every two seconds, with orange numbers from 80 °C and red from 95 °C. Hover for tenths of a degree. When neither sensor is available the regular icon returns.

UnSynapsed reads the system management controller without elevated access. It displays the CPU die average where available, otherwise the reported die maximum or an estimate from active core sensors. The GPU value averages active GPU sensors. A reviewed Smart Fan Curve uses the CPU die maximum or the hottest active GPU sensor for the selected source. An estimate cannot drive a curve. If a required reading fails, the session stops and attempts to restore the previous fan setting.

### Run the AppImage

On Ubuntu 22.04, use version 0.7.1 or later. Earlier Linux builds can fail at startup because they require a newer version of glibc. If this prevents you from opening the app to update it, download the [latest release](https://github.com/remesis/UnSynapsed/releases/latest) and replace the old file.

Linux x64 releases include `UnSynapsed-Linux-x64.AppImage`. It bundles the XKB keyboard libraries and uses your system’s graphics drivers. Keep the image in a writable folder and run it directly. For a release, [verify the file](#verify-a-download) first. Test builds from GitHub Actions are unsigned.

```sh
chmod +x UnSynapsed-Linux-x64.AppImage
./UnSynapsed-Linux-x64.AppImage
```

If your system cannot mount the image, try `./UnSynapsed-Linux-x64.AppImage --appimage-extract-and-run` or use the Linux `.tar.gz`. Keep the original AppImage name for updates. Set up launch at sign-in after moving the file to its permanent location.

Both Linux formats share your settings and use the same hardware permissions. Neither installs system rules. To see the bundled rules and notices, run `./UnSynapsed-Linux-x64.AppImage --appimage-extract` in an empty folder containing the image. Look in `squashfs-root/usr/share/doc/UnSynapsed/`.

### Linux device permissions

If the app reports `Permission denied`, open **Settings > Devices > Linux device permissions**. When a USB control interface is known, the app offers a rule for that model.

1. Find the affected USB device or receiver, choose **Review command**, then **Copy setup command**. Copying alone doesn’t install the rule.
2. Open a terminal on the host desktop. On Bazzite, use Desktop Mode outside Distrobox or other containers. Paste the command, press Enter and enter your password if asked. It writes a rule under `/etc/udev/rules.d/` and reloads udev. Repeat for each affected device.
3. Exit UnSynapsed, unplug and reconnect each USB cable or receiver, then open the app as your normal desktop user. If access still fails, run `./UnSynapsed --inventory` from the extracted folder and report the USB IDs, interface numbers and exact error.

The rule gives apps in the active desktop session access to that model’s control interface. It can also carry input events. Only grant access on a trusted computer. Leave the GUI running as your regular user.

Some keyboards, including the Huntsman V3 Pro family, have no Linux `hidraw` node for interface 3. If the app shows the **entire USB device** warning, its command grants desktop apps USB access to that model, including keyboard input. Review the command before granting access. UnSynapsed checks the USB layout and the 90-byte feature report, and leaves the input drivers attached. To revoke this access, remove the matching `70-unsynapsed-xxxx-usb.rules` file, reload udev and reconnect the keyboard.

If the per-device command is missing, check your USB ID in the [optional access rules](../devices/70-unsynapsed-local.rules) or the [audio rules](#usb-audio-permissions). Keep the rules you need and install them from the extracted archive or repository root. The Kraken Tournament Edition uses HID interface 5. For Switchblade, use the [separate Switchblade rules](switchblade.md#check-access).

```sh
sudo install -m 644 devices/70-unsynapsed-local.rules /etc/udev/rules.d/
sudo udevadm control --reload
```

Unplug and reconnect the USB device, then start UnSynapsed as your normal user. The Naga V3 Pro stock receiver (`1532:00E8`) uses interface 3 for settings. The v0.1.0 executable and its bundled rule both select interface 0. That receiver needs both the corrected build and the updated rule.

If **Check receiver** works but scanning fails with a permission error, expand **Pairing permissions** under that receiver and repeat the steps with its separate command. Discovery uses interface 1, which can also carry keystrokes and mouse input. Only allow this on a trusted computer. After pairing you can remove just the extra `70-unsynapsed-XXXX-pairing.rules` file from `/etc/udev/rules.d/`, reload udev and reconnect. Ordinary settings use the original rule. The [optional pairing rules](../devices/71-unsynapsed-pairing.rules) show both interfaces for each supported receiver.

On the **DeathAdder Elite** (005C) and **Mamba TE** (0046), the DPI buttons use USB interface 1. Normal mouse settings use interface 0. If Linux denies access to the buttons, expand **DPI button access** under the mouse in **Settings > Devices > Linux device permissions**. The extra command appears only for a matching button report on the standard Linux HID driver. It lets apps in your desktop session read keyboard input from this mouse model too. Use it only on a trusted computer. Reconnect the mouse and choose **Retry playback**. To revoke that permission, remove just the matching `70-unsynapsed-005c-dpi.rules` or `70-unsynapsed-0046-dpi.rules` file from `/etc/udev/rules.d/`, reload udev and reconnect the mouse.

If Local playback reports **OpenRazer**, its [mouse driver](https://github.com/openrazer/openrazer/blob/master/driver/razermouse_driver.c#L6475-L6514) converts the DPI buttons to F13 and F14 before the reports reach UnSynapsed. Extra permissions won’t restore the original signals. UnSynapsed leaves the driver and normal keyboard input alone.

Other models may need access to their specific hidraw interface, video device or USB serial port. Grant access only to the device in use.

#### USB audio permissions

Audio playback can work even when Linux blocks the separate HID interface for device settings. Check the [optional audio rules](../devices/70-unsynapsed-audio.rules) for your USB ID. Some of these interfaces also carry media keys. Keep only the entries you need, then run the following from the repository root or a package that includes the file.

```sh
sudo install -m 644 devices/70-unsynapsed-audio.rules /etc/udev/rules.d/
sudo udevadm control --reload
```

Exit UnSynapsed from the tray, reconnect the receiver and try a read as your usual desktop user. For the BlackShark V2 Pro (2023) receiver, run `./UnSynapsed --read-controls 0555`. Substitute your device ID for other models. Leave the headset awake during the check.

### Multiple Raptor monitors on Linux

With two Raptor 27 (165 Hz) stands connected by USB, open the dashboard and select either monitor. The card and tab titles use (1) and (2) to distinguish the connected monitors. Opening a monitor leaves the selected profile unchanged.

UnSynapsed reads the selected monitor’s picture settings through DisplayPort, HDMI or USB-C. It matches the USB serial to the monitor’s EDID serial locally. If the match is missing or ambiguous, the USB lighting controls remain available. No serial numbers are stored in the profiles. Stop any active lighting or refresh rate rule for the monitor before switching cards.

For command-line diagnostics, quit the desktop app and specify the ports explicitly. These optional overrides are independent. Replace the example names with your own.

```sh
grep -ilE '^(0f12|0f28)$' /sys/bus/usb/devices/*/idProduct
grep -l '^enabled$' /sys/class/drm/card*-*/enabled
UNSYNAPSED_RAPTOR_USB=1-2.3 UNSYNAPSED_RAPTOR_DRM=card1-DP-3 ./UnSynapsed --read-controls 0F28
```

### Artwork

The Sidewinder logo, interface icons and [device artwork](../assets/devices/README.md) are embedded in the executable. Source builds and portable downloads use the same product images, side views and clickable regions. The app decodes product images as needed. No artwork downloads or companion files are required.

### Opening the app and using the tray

Open the tray menu and choose a device to see its profiles. Choosing a linked name switches to its onboard slot. **Local** uses compatible live controls or approved local playback. A local profile can include settings that only the editor can load. The window stays hidden for ordinary switches and opens if you need to confirm a write or resolve an error.

If you reconnect a device or change a pairing while the menu is open, reopen the menu before choosing a profile. Each entry belongs to the connection that supplied it, even when only one device was present. UnSynapsed leaves devices without an identifiable connection out of the menu.

Closing to the tray stops [app mic processing](controls.md#check-or-stop-app-audio-on-any-platform) by default. If you chose to keep it active for this session, choose **Stop app mic** in the tray or quit UnSynapsed to stop it.

Choosing **Quit UnSynapsed** stops microphone sessions and mixers immediately, even while a save finishes. If you cancel the exit or a backup fails, start those sessions again when you’re ready.

Opening another copy with the same local data directory brings back the existing window. Only one instance of UnSynapsed can manage the devices at a time. This also applies across portable folders. Quit other device controllers before changing settings. They do not share UnSynapsed’s lock.

Use **Settings > General > Auto-launch > Quit UnSynapsed** to exit the app. When **X** hides the window, you can also right-click **X** and choose **Quit UnSynapsed**. Both actions use the same checks for pending work and unsaved changes as **Exit** in the tray. Without a working tray, **X** requests an exit too.

On Windows, **X** and **Alt+F4** hide the window when the tray icon is available. Click the icon or right-click and choose **Show Window** to return. Closing the window during a recording stops capture and keeps the draft open. Exiting prompts you to save unsaved macro changes.

If other windows stutter when UnSynapsed has focus on a G-SYNC display, try **Settings > General > Display > Use Windows desktop composition**. Choose **Exit** from the tray, then reopen UnSynapsed. This changes how the app draws its window and leaves your monitor and driver settings alone.

The **Display** card shows the active renderer. **DirectX 12** means the new setting took effect. **OpenGL** is the default and the fallback if DirectX setup fails. If the window won't open, run `.\UnSynapsed.exe --opengl` in PowerShell from the app folder. This uses OpenGL for one session. Clear the checkbox to keep using it.

On native Wayland with a tray icon, **X**, **Alt+F4** and the taskbar’s **Close** command remove the window from the taskbar. UnSynapsed keeps running with your drafts open. Choose **Show Window** in the tray or launch UnSynapsed again to return. **Minimize** keeps a taskbar entry. Choose **Exit** in the tray to quit. If the tray disappears, the window reopens. Without a tray, closing the window quits after any prompts for unsaved work.

Exit the desktop app to run `--status`, `--probe`, `--check-device` or `--read-controls`. Inventory, catalog queries and offline draft checks can run while the app is open.

### Verify a download

Choose the archive or AppImage for your operating system and processor from the [latest release](https://github.com/remesis/UnSynapsed/releases/latest). For macOS, choose `arm64` for Apple Silicon or `x64` for Intel. Keep its original filename until verification.

1. Save your download, its matching `.sig`, `UnSynapsed-release.json` and `UnSynapsed-release.json.sig` together.
2. Use the [verification script](../tools/verify-release.py) and [public key](../release/public-key.hex) from a trusted source checkout of this release. Compare the key with an independently trusted copy. Keep the same key for future updates.
3. Run the commands below from the checkout with Python 3. Substitute the version and path for your download. Installing `cryptography` is a one-time step. The verifier works offline.

```sh
python -m pip install "cryptography>=41"
python tools/verify-release.py --version 0.8.0 ../downloads/UnSynapsed-Windows-x64.zip
```

The verifier checks both Ed25519 signatures and matches the file name, size and SHA-256 checksum to the signed release. It also accepts standalone executables with their signatures. Stop if any check fails. Extract a verified archive before running it. For an [AppImage](#run-the-appimage), keep the original name. For a standalone executable, rename it to `UnSynapsed.exe` on Windows or `UnSynapsed` on Linux and macOS. On Unix, use `chmod +x UnSynapsed` if needed.

These are project signatures. Windows Authenticode and Apple Developer ID signing and notarization are separate, and those credentials are not included. Your OS may display a publisher warning.

### Device firmware

Open **Settings > Devices > Device firmware** and choose a connected device. For another unit of the same model, open its numbered dashboard card first. **Read installed firmware** reads the connected hardware offline where supported. **Check firmware** also looks up Razer’s published version for that model. A receiver can have its own version. Check a shared dock separately.

Read each result by component. A matching version describes only the device or receiver on that line. If the page names another USB connection, select that ID to check the other component. A missing response means this read produced no usable number. A missing listing means Razer gave no number for that component. If the format differs or the updater guide cannot be verified, use **Razer Support** to check your exact model.

Some audio receivers report just one component at a time. The check leaves the current connection mode alone. A receiver version only describes the USB receiver. Supported cameras on Windows and Linux can report firmware without starting a video stream. Stream Controller and Stream Controller X show their three-part installed versions without comparing them to four-part Synapse versions.

For Kraken V4, select the **056B** USB cable to read the headset or **056C** to read the receiver. Each reports its own version. The check never switches the receiver into another mode to read the headset.

For Freyja and Soma Sensa HD Haptics, connect the USB receiver and wake the seat. The receiver has a separate version. If only that version appears, check that the seat is powered on and paired, then read again. These checks do not use Bluetooth.

Ripsaw HD reports its version through the **0D03** USB control interface. The capture and audio interfaces alone cannot supply the version.

The online check requests the selected model’s public Synapse manifest from `apps.razer.com`. Serial numbers, installed versions and profile data stay local. Opening Settings starts no online lookup. If you hit a request limit, wait for the countdown before trying again.

The app saves the last device reading per connection and the last listing per model. After a restart, reconnect or loss of device communication, saved versions become history. If the device worker stops, reopen UnSynapsed. Check again to compare the connected device against a fresh listing. A failed or expired check cannot confirm an update.

Some versions require another device such as a HyperFlux V2 pad. If that connection is missing or the updater guide cannot be matched to the model, the listing stays visible without an update recommendation. The app links to reviewed Razer Support articles for the selected model. Opening a guide or support page requires a separate click.

A guide labeled with a model number can be available before you check online. Match that number to the label on your device first. For example, the [Goliathus Chroma guide](https://mysupport.razer.com/app/answers/detail/a_id/1637) applies to **RZ02-025001** only. These [separate guides](firmware-listings.md) supply no version for comparison.

Features can require a newer version than the one listed. For example, Viper V2 Pro needs mouse firmware **2.0.2.0** or later for 8,000 Hz on a compatible receiver with one device paired. A listing of **1.4.1.0** can match the installed version and still fall short of that minimum. Refresh the polling controls to check the live rate and available choices. For Kitsune in PC mode, the Synapse support minimum describes when Synapse considers the device supported. It does not establish which updater to use.

If Razer lists an updater guide, confirm the exact model and connection on that page before downloading anything. Some listings are incomplete or older than Razer Support. Use **Razer Support** to check missing versions. For laptops, check BIOS, embedded controller and GPU firmware (VBIOS) separately for your exact configuration. UnSynapsed never installs or flashes firmware.

### Manual updates

**Settings > About > Updates > Changelog** shows the English notes bundled with the app. The first launch records the version. After upgrading from a recorded older version, **Show changelog after updates** can open the notes once. Expand **Relevant to your devices** to see changes grouped by feature for your connected hardware. **Full changelog** always includes every entry and highlights matches even when the summary is closed. Both views work offline. If the bundle is missing or invalid, the app skips it.

An explicit update check can also show an unsigned preview of the GitHub release text. The app never follows links in this text. Use **View release on GitHub** to open the project’s page for that version.

**Settings > About > Updates > View repository** opens the [project on GitHub](https://github.com/remesis/UnSynapsed) in your default browser. For a manual download, choose [Releases](https://github.com/remesis/UnSynapsed/releases). Exit the app, including the Windows tray process, before replacing a portable installation. Profiles and macros are stored separately.

**Check for updates** contacts GitHub only when you click it. The request does not send your installed version, hardware details, profiles or macros. UnSynapsed compares versions locally and verifies the signed manifest before offering an update. **Not now** dismisses the prompt without downloading an executable.

Save device edits first. **Yes, install and restart** downloads the matching portable executable, checks the signed size and SHA-256 digest, closes the app normally and restarts it. The replacement must complete its first frame before it acknowledges startup. If startup fails, the updater tries to restore and reopen the previous executable. If another process changed either executable while the new version was starting, the updater stops the rollback and keeps the recovery files. It leaves settings and companion files alone.

The portable app needs its original filename and a writable folder. The updater replaces only the executable or the complete AppImage, preserving your installation format. Use a full archive when companion files outside the executable change.

**Upgrading on Linux?** The in-app updater leaves installed rules unchanged. If a device or pairing scan reports a permission error, open **Settings > Devices > Linux device permissions**. You can review a command for that device or receiver. The Linux archive also includes the [device and pairing rules](#linux-device-permissions) and the [USB audio rules](#usb-audio-permissions).

Maintainers can find build and signing instructions in [Preparing a release](releasing.md).

### Diagnostics

#### Copy a device report

Choose **Copy device report** beside a failed setting. If the device won't open, try **Devices & Modules > Connected hardware** or **Settings > Devices > Connection status**. You can also find the report in device help or **Overview** on supported pages.

When a mouse profile fails to activate, **Activation step** can identify the check that stopped it. **Device status** stays unknown unless that mouse returned an explicit rejection. The report leaves out the actions and profile names.

Review the English report, then choose **Copy report** to put exactly that text on the clipboard. Save details shown above the report stay local. Opening or copying the report uses the current session’s information. It sends no hardware commands, runs no diagnostics and uploads nothing. To update a reading, close the preview, select **Read controls** or **Rescan USB**, then reopen the report.

The report includes the build, OS family and inventory result. Where available it also includes the catalog model and connection IDs, route, active slot number, last matching operation, read counts, up to four unavailable control names and a numeric device status. The first unavailable control stays separate so the status of one read cannot be mistaken for another. An `unknown` field means the app could not verify it. The report omits serials, paths, usernames, profile names, macros, assignments, tokens, screen contents, raw error text and device replies.

#### Trace lighting playback

To trace a lighting problem, exit UnSynapsed from the tray and open PowerShell in the source checkout. Use the [build prerequisites](../README.md#build-from-source) and run the app with tracing enabled.

```powershell
$env:UNSYNAPSED_FRAME_DEBUG = "00CD"
cargo run --locked
```

Use the hexadecimal connection PID from `--inventory`, or `1` to trace all
connections. The trace is off by default and is read once per process. It
reports playback events, ownership or profile-check failures, brightness
changes and restoration results where available. USB ARGB also reports frame
statistics. For ARGB statistics alone, set `UNSYNAPSED_ARGB_FRAME_STATS=1` instead. Review output before sharing it. To disable the trace,
exit the app and run `Remove-Item Env:UNSYNAPSED_FRAME_DEBUG` in PowerShell.
Ordinary app startup can resume saved automations even when tracing is enabled. Use the read-only commands below for hardware checks.

For matrix Quick Effects and Studio layers with row transfers, the live controls show the rate for each device after about two seconds. The local device report and trace include detailed counters while the effect plays. **Submitted** counts images with one or more accepted rows after all required rows and any mode latch succeeded. **Skipped** counts ticks that needed no new rows. The rate uses submitted images divided by elapsed time. Long gaps between ticks are reported separately, so missed deadlines never inflate either count. Compare the target interval and longest gap with the total time spent on routine guards, full profile reads, layout checks and periodic ownership checks. The last three totals include their check counts.

These are host transfer measurements. They do not measure the LEDs' refresh rate. Paused or fully dimmed output, Ambient, game overrides, independent ports, staged transfers and devices with a separate frame protocol can have no sample.

#### Run a diagnostic

The report suggests a command you can run separately. Use `UnSynapsed --help` to list commands. Unknown options, invalid argument counts and failed inventory scans return a nonzero exit status. Exit UnSynapsed from the tray before running a hardware check. Review any terminal output before sharing it.

On Windows, the portable executable opens as a desktop application. PowerShell can return the prompt before diagnostics finish. Use a pipeline when you need to wait for output.

```powershell
.\UnSynapsed.exe --audit-catalog | Out-String
```

| Command | Action |
| --- | --- |
| `UnSynapsed --catalog [FILTER]` | Lists the offline product catalog, transport IDs and available controls. |
| `UnSynapsed --check-catalog [FILE]` | Compares the local Synapse dashboard cache or an exported AvailableDevices.json with the compiled table. |
| `UnSynapsed --audit-catalog` | Emits the compiled model and connection inventory as JSON. No device access or profile reads. |
| `UnSynapsed --read-controls PID` | Prints the build and reads controls by hexadecimal connection ID. On supported models it also checks button layers, the active slot or the special-key report format without recording input. A supported Bluetooth ID requests a scan of the paired device family. Use the desktop app for network lights. |
| `UnSynapsed --test-polling PID` | Windows only. Use the USB ID of the connected mouse, receiver or dock from `--inventory`. Keep the test window active and move in wide, fast circles until it closes. The first second is excluded. The next ten measure reports delivered to Windows. Motion, foreground focus and Smart Polling can affect the result. |
| `UnSynapsed --read-controls 00E3` | Checks both button layers on the original Basilisk V4 Pro receiver. Use `00E2` for the wired connection. Input 14 is the profile button. Input 57 also reports whether the app recognizes the live format for each layer of the Hypershift button. If both layers echo the same mode, the receiver check repeats the reads in reverse order and reports whether the actions differ. The live bank (slot 0) and each stored slot are checked independently. The report omits assignments. The DPI stage summary checks the active slot’s record numbering and third axis without repeating the DPI values. |
| `UnSynapsed --read-controls 0096` | Checks the Naga X scroll click and side buttons in slot 1. The layer check reports which selectors the mouse echoed without printing the assignments. |
| `UnSynapsed --read-controls 00B7 --via 00B3` | Checks a paired DeathAdder V3 Pro through its HyperPolling Wireless Dongle. Substitute the mouse and receiver IDs for another supported pair. Reports the polling source and available rates when the receiver answers. |
| `UnSynapsed --read-controls 0116` | Checks Switchblade key and display access separately, without sending images or reading keystrokes. Use `0114` for the DeathStalker Ultimate. |
| `UnSynapsed --read-controls 02A7` | Checks actuation, Rapid Trigger and Continuous Rapid Trigger on a wired Huntsman V3 Pro Tenkeyless. The switch checks report counts and availability, without individual settings or profile names. Use `02A6` for the full-size keyboard or `02B0` for the Mini. |
| `UnSynapsed --read-controls 0067` | Checks both layers of the Naga Trinity’s wheel tilts and sensitivity buttons in slot 1 and the active slot. “Verified pair (fixed mode)” means both requests gave consistent results in both orders, with the same mode byte. The report omits assignments. |
| `UnSynapsed --read-controls 00E8` | Checks a Naga V3 Pro on its own receiver. Use `00E7` for the cable. The readout includes the active slot, DPI, Smart Tracking, polling and battery when available. It skips macro and button data. |
| `UnSynapsed --read-controls 00A7` | Checks a wired Naga V2 Pro. Use `00A8` for its own receiver or `00A8 --via 00A4` for the original Mouse Dock Pro. The layer check compares Standard and HyperShift without printing assigned keys. Leave the mouse awake on the same profile. |
| `UnSynapsed --inventory` | Lists Razer product IDs, names, controls, interfaces and usages. For unknown or shared IDs, check the reported USB product label and revision before sharing the output. It sends no configuration commands. |
| `UnSynapsed --status` | Reads the connected USB list, V2 charge and verified V3 dock pairing. No writes. |
| `UnSynapsed --check-device PID` | Checks one dedicated route, including the active settings, live bindings, both layers of all five saved profiles and macro references. It refuses USB writes and exits with an error on incomplete reads. Use 00F1 for Mouse Dock V2 Pro, 00E7 for V3 USB or 00E8 for its receiver. |
| `UnSynapsed --probe` | Reads supported devices and prints a summary without serials, macro contents or key assignments. |
| `UnSynapsed --check-drafts FILE` | Parses local drafts and checks their hardware encoding without opening the mouse. |
| `UnSynapsed --check-buttons PID [DB]` | Previews assignments and supported profile settings for a hexadecimal connection ID. Leaves the library and device unchanged. |
| `UnSynapsed --import-buttons PID [DB]` | Merges supported assignments, named macros and settings for one catalog model into the local library. |
| `UnSynapsed --check-profiles [DB]` | Checks the local Synapse 4 device records or a copied IndexedDB directory. No device or file changes. |
| `UnSynapsed --import-profiles [DB]` | Imports supported profiles and referenced macros into the local library and checks the result. |
| `UnSynapsed --check-macros [PATH...]` | Checks the [selected sources](#supported-macro-sources) and onboard encoding without changing files or opening a device. A local-only macro can import successfully and still fail this stricter check. With no paths, reads the local Synapse 4 store on Windows. |
| `UnSynapsed --import-macros [PATH...]` | Merges the same sources into the shared local library and verifies the saved copy. |

If a shortcut, profile or another macro still refers to a missing macro, UnSynapsed reserves that name during import. This keeps the old action from triggering a new macro. If the command can’t read desktop settings, you can still import profiles that add no macros. Resolve the settings error before adding macros.

## Validation and limits

The [native checks](../CONTRIBUTING.md#checks-and-test-builds) run formatting, Clippy and tests on Windows, Ubuntu and macOS for code changes ready for review. Drafts run on Ubuntu and documentation-only changes get a quick diff check. CI fetches locked Rust dependencies before switching Cargo to offline mode. Code pushes to `main` also produce unsigned release candidates. Hardware tests, signing and publication are separate steps.

**The Naga V2 Pro uses experimental catalog controls.** Windows checks read DPI, polling, charge status, battery threshold, standard tracking distance and two live zones on a wired V2. A separate wired check changed, read back and restored one button on the unattached six-button plate without changing either saved slot. The physical press and the new layer checks through a receiver still need testing.

Some V2 firmware reports Standard for both layers. UnSynapsed checks the replies in both orders. When you select a local profile, a matching action on the reported layer can stay untouched. If both actions match, another button with the same fixed mode in that profile must demonstrate that the layers work independently before a single-layer edit. A [reviewed restore of the profile switch](#storing-profiles-on-the-device) can explicitly replace both layers together. A fixed layer reply still blocks new onboard macro allocation.

If the first Standard reply after HyperShift repeats the HyperShift action, or only the reported length changes on a recognized action, UnSynapsed rechecks both layers in both orders. It never retries a write to resolve that mismatch.

If you still see **Unstable layer replies**, exit from the tray and run `UnSynapsed --read-controls 00A7` over USB or `UnSynapsed --read-controls 00A8` with the original receiver. For the original Mouse Dock Pro, use `UnSynapsed --read-controls 00A8 --via 00A4`. The diagnostic checks selected inputs on the live mapping (slot 0), the built-in profile (slot 1) and the active saved profile. If the affected input and slot appear, the two `02/8C` lines show which replies changed without revealing your keys.

The V3 and dock share a connection. A dash means the battery level is unknown. When the charge report fails, a valid percentage stays visible without the charging icon. A temporary loss of charging status leaves an existing low-battery polling cap unchanged until the next confirmed reading. The dock Pairing tab checks existing pairing and opens the pairing utility. Cloud modules and account services are unavailable.

The Windows hardware pass used a Naga V3 Pro connected through a Mouse Dock V2 Pro. A read-only scan covered all 33 switches across both layers on the live mapping and five saved profiles. Some reports echoed a stale layer or payload length. The allocation scan reserves every macro ID it sees across repeated reads. Automatic cleanup requires exact assignment reports and stops if they are ambiguous.

A separate test with that mouse and dock changed, read back and restored polling, live DPI, brightness on four zones, sleep timeout, low-battery threshold, Smart Dimming, wheel settings and Smart-Reel. The wheel acknowledged Free-Spin while charging but stayed in Tactile. With the mouse awake off the pad, Free-Spin and restoration to Tactile both succeeded. An unassigned, delay-only test macro was uploaded, verified and deleted. This test did not play any macros or change button assignments, saved DPI stages, calibration or pairing.

A simulated HID device exercises profile writes, multi-page macro creation, deletion, remapping and rollback. Live lighting tests count simulated transfers and model frame timing. They do not measure wireless battery drain. On Windows, the wired V3 and its stock receiver exposed their control reports on USB interface 3. Read-only checks verified DPI, polling, all 66 active assignments, all three stored mouse lighting zones and the cross-profile macro scan on both connections. Stock receiver writes and physical devices on macOS and Linux still need testing. Bluetooth support uses BlueZ on Linux and Core Bluetooth on macOS. Automatic firmware updates, firmware installation, exact reproduction of every Chroma Studio effect, Synapse cloud profiles and arbitrary command lines are outside this build.

## References

See [Contributing](../CONTRIBUTING.md) and [Adding a mouse](adding-a-mouse.md). The device definitions are compiled into the app. Unknown product IDs cannot send configuration writes.

The receiver model lists come from the [Synapse compatibility table](https://apps.razer.com/synapse/dashboard/DualDongleCompatibleDevices.json) and product-specific middleware. The lighting implementation uses observed command formats from the desktop IoT SDK and per-product middleware. The app contains no vendor SDK or JavaScript runtime.

The V3 sensor implementation uses observations from product 231 and the [OpenSynapse sensor report notes](https://github.com/JohnsonRan/OpenSynapse/blob/a7986f14475cb7338a0047955fa605b3a1634f9c/internal/razer/info.go#L62-L95). Other public protocol references include [OpenRazer's command definitions](https://github.com/openrazer/openrazer/blob/master/driver/razerchromacommon.c), [Secretarybird's wheel research](https://github.com/infinityInfinite/secbird/pull/62), [Mouse Dock V2 Pro reports](https://github.com/infinityInfinite/secbird/issues/61), [Naga protocol notes](https://github.com/Renari/naga-synapse/blob/main/PROTOCOL.md) and [OpenSnek's V3 Pro hardware captures](https://github.com/gh123man/OpenSnek/tree/main/captures/usb/2026-10-18-naga-v3-pro-wired). Razer describes the wheel modes in its [Naga V3 Pro announcement](https://www.razer.com/newsroom/product-news/razer-unveils-the-naga-v3-pro).

[MIT license](../LICENSE). Third-party crates retain their own licenses.
