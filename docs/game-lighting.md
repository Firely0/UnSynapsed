# Game lighting

[User guide](guide.md) · [Chroma Studio](controls.md#lighting-and-displays) · [Native integration kit](../integrations/chroma/README.md)

Open **Settings > Lighting**. Keep **Manage device lighting** enabled globally and for the devices you want to use. Close other Chroma servers, enable **Allow Chroma game lighting** and start your game. UnSynapsed must stay running. Ordinary lighting can run in the tray. Reactive lighting requires the focused window.

## Will my game work?

| How the game sends colors | What to do |
| --- | --- |
| Local [Chroma REST](https://assets.razerzone.com/dev_portal/REST/html/index.html) | Enable the game's own Chroma option. Local HTTP works with the standalone app. |
| Configurable [Chroma WebSocket](https://assets.razerzone.com/dev_portal/websocket/html/index.html) | Select the loopback address below. Use the secure endpoint for a browser. |
| A game or plugin you develop | The [native kit](../integrations/chroma/README.md) can send frames, effects, animations and lighting events to the running app. |
| A game that requires Razer's signed runtime or a fixed vendor service | The developer needs to support a compatible local integration. Enabling this setting alone cannot switch that game over. |
| No game lighting support | [Ambient](guide.md#ambient-in-chroma-studio) can follow what is on screen on supported systems. It will not receive events such as damage or low health. |

The portable archives include the optional kit in `integrations/chroma/`. On Windows choose `x64` or `Win32` to match the **client**. The Linux kit targets x64. The Mac library is universal. Keep the library beside your own integration. UnSynapsed does not install it, register a system component or change any game files. The standalone downloads, AppImage and in-app updater carry the host itself. The kit is unnecessary for an existing compatible REST game.

If you develop a client, check the [compatibility table and optional C++20 loader](../integrations/chroma/README.md#which-clients-can-initialize) before initializing. An application that requires every export in the reference Unicode loader will fail at startup.

Some native clients [validate the Razer signature](https://doc.wyvrn.com/docs/chroma-sdk/chroma-cpp-sdk/#security). UnSynapsed has its own API library and does not supply or impersonate a signed Razer component. Do not replace game or system libraries.

## Older games that query one model

Check the connection in [the offline catalog audit](catalog-audit.md). The legacy model queries cover a small list of devices. A game sending colors to a device class can work on many more models.

The desktop can report eligible arrivals for the following model queries. Each player still checks the device before showing colors.

| Class | Models and connection IDs |
| --- | --- |
| Keyboard | Ornata Chroma `021E`, Huntsman `0227`, BlackWidow Elite `0228` |
| Mouse | DeathAdder Elite `005C`, DeathAdder Chroma `0043` and wired Naga Epic Chroma `003E` |
| Keypad | Tartarus Chroma `0208` |
| Headset | Kraken 7.1 Chroma `0504`, Kraken 7.1 V2 `0510`, Nommo Chroma `0517`, Nommo Pro `0518` |
| Chroma Link | Chroma HDK `0F09`, Kraken Kitty's separate lighting controller `0F19` |

**DeathAdder Chroma, wired Naga Epic Chroma and Tartarus Chroma** require a live check first. Connect directly over USB with static lighting on. The wheel and logo (`0043`), wheel and number pad (`003E`) or backlight (`0208`) must each return a stable, lit color and brightness. Game lighting can then update those colors up to four times a second. It leaves the mode, brightness and saved settings alone. On exit it restores only colors it still owns.

If a check fails, check the lights and reconnect the device or restart game lighting. The Naga Epic Chroma dock (`003F`) has a different connection and stays out of this list.

If a query returns zero, check lighting management, the current connection and app permissions. Some earlier Chroma devices only acknowledge effect changes. For example, BlackWidow Chroma `0203` can receive a reviewed preset but cannot report the previous effect for automatic restoration. It stays out of the game inventory. A successful REST command can still set a color on an offline canvas.

## Control who gets the lights

Settings lists connected clients by the titles they supply. A title can be shared by different clients. Anyone on this computer can use the same title. A client may report that it is in focus.

- **Pause** stops an app from controlling lights while leaving it connected.
- **Allowed devices** lets you keep a game on the keyboard while another app lights the mouse. Each client can use only the device types it registered.
- **Priority** lets one app take precedence. Ties favor the client reporting focus, then a game over a background app, then the newer registration. Registering without sending colors does not take the lights from an active client.
- **Reset** removes that title's saved preferences. You can change saved entries while a client is offline.

Games can send colors for keyboards, mice, headsets, mouse mats, keypads and Chroma Link. UnSynapsed maps them to each connected device's available layout or zones. A game can target a supported model by its public SDK GUID. The virtual Desktop canvas projects onto the requested device classes. It does not know where you physically placed your peripherals.

Device counts include each eligible mouse and dock once, even when several editors show the same connection. While the desktop uses the paired Naga V3 Pro editor, a sleeping mouse makes both outputs unavailable until the route is verified again. The keyboard can stay available. A shared virtual Chroma Link stream counts separately. Games still address the entire class or a supported model.

**Mouse Dock V2 Pro** can also follow the first Chroma Link color on its own, with another supported mouse such as Naga V2 Pro, or while a Naga V3 Pro is selected on its cable. This route uses one live zone, even though Studio shows eight positions. Choose a visible built-in effect such as Spectrum Cycling and turn brightness up first. The app checks both receiver slots, the current and stored effects and both brightness readings before taking control. It sends only temporary color changes. Stop the game to restore the original effect. Another lighting controller, a changed pairing or an unverifiable reading can prevent playback or restoration. Fast changes can be skipped.

If a Naga V3 Pro sleeps while its Mouse Dock V2 Pro connection is selected, the game waits for the same receiver, paired devices, radio slots and onboard profile. Before resuming a painted effect, UnSynapsed checks the last colors and brightness again. A manual edit takes priority. If a game closes while the mouse is still asleep, the app cannot safely restore those colors later.

Each registration has a session number while connected. Two clients with the same title keep separate frames and session numbers. They share one set of saved permissions. A lower rank number means higher priority. The focus status comes from the client. A client that never reports focus can still send colors.

Open **Live lighting details** on an individual session. **Registered devices** shows what that client requested. **Allowed devices** reflects your settings, and **Available outputs** shows eligible connected types before those permissions. **Controlling now** counts only current contributions to eligible outputs. If another app overrides every connected model, a background frame can still be waiting underneath. **Model overrides** lists model-specific contributions, including those waiting for a device. The last accepted frame time updates on successful paints and stored effect selections. A heartbeat, a saved effect awaiting selection or a rejected frame leaves it unchanged.

A **Connected** status confirms the session. **Sending colors** shows the device types the client is driving. The connection still needs a working live lighting route, enabled zones and permission to use them. A device that accepts a static color may not accept live frames. Game colors do not replace onboard profiles.

Mouse mats use the game’s clockwise 15- or 20-position canvas. On the wider Strider Chroma, some neighboring positions share a segment. The app blends them across the 19 lights so single-position effects stay visible.

The original Kraken Kitty uses the [Chroma Link layout introduced in SDK 3.8.6](https://developer.razer.com/works-with-chroma/chroma-sdk-changelog/). A game sending only the headset canvas will miss its separate lighting controller.

For the Chroma Hardware Development Kit (HDK), configure the strips first. The app checks which ports and LEDs are active and applies game colors to those LEDs. It does not rescan the strips or change the port configuration.

The wired DeathAdder Elite can update the wheel and logo up to four times per second. Enable both lights and choose lit effects with brightness above zero before starting a game. A game can cover a running Studio scene. The app checks both levels and effects before giving the lights back. The Kraken V4 Pro supports game colors through its OLED hub. USB cable and Bluetooth connections can have different capabilities.

On **Kraken V4 X Sensa HD Haptics**, **Kraken Kitty V3** and **Hammerhead V3 Chroma**, connect by USB with the built-in **Spectrum Cycling** effect active and lighting on. Only devices that pass the live mode, effect and single RGB zone checks can play a shared headset color. Slow reads may skip quick changes. Stop the game to restore the original mode and effect.

Older Kraken USB headsets with product IDs `0504`, `0510`, `0527` and `0560` share one color across their lights. Use Static or single-color Breathing with a visible color and brightness above zero. The app can send one color change per second, so brief cues can be missed.

Aether lights, Hue Entertainment areas and the Seiren Emote display have a separate **Follow Chroma Link during this stream** option. Start the stream yourself and opt in again after stopping it. A game cannot discover, pair or start these devices.

Key Light Chroma (030C) supports the light’s advertised hardware effects. Its lighting manifest marks it as hardware effects only, even though it also lists Studio. The app leaves continuous lighting and Chroma Link unavailable on that model.

For the Seiren Emote, play an animation with two or more frames. [Razer’s Chroma Link layout](https://developer.razer.com/works-with-chroma/razer-chroma-led-profiles/) uses channel 1 as the background. Channels 2–5 light pairs of columns from left to right. The game uses the animation’s brightness. The animation keeps its place and becomes visible again when the game stops sending colors or you turn off the option.

Stop game lighting, exit the game or use the device's own lighting controls to take back control. UnSynapsed restores earlier lighting where the route supports it and leaves detected external changes alone. A stalled REST session expires after 15 seconds without a valid request. WebSocket clients use ping and pong to stay connected.

## Link a local lighting bridge

If you develop a companion app that already controls your own lights, you can receive the five Chroma Link colors on the same computer. The [protocol and Python example](https://github.com/remesis/UnSynapsed/tree/main/integrations/lighting) include a simulator with five lamps. Use the source version that matches your desktop. This experimental interface needs a compatible companion. It does not scan for controllers, load plug-ins or supply a general driver.

1. Give one trusted app exclusive control of the lights you plan to use. Keep those lights out of any other RGB stream.
2. Enable **Allow Chroma game lighting** under **Settings > Lighting**. In **Local lighting bridge**, choose **Pair**. Enter the displayed port in your companion. For the simulator, run `python integrations/lighting/demo.py` in a private terminal from the project root.
3. Check the app name, then enter the eight digits shown in that app in UnSynapsed. The name and capabilities come from the app. A correct code ties the request to that connection. It cannot tell you who published the app.
4. Choose a Chroma Link channel from 1 to 5 for each zone. All start **Off**. Choose **Share for 2 hours**, then confirm the same mapping in the other app. Finish pairing within two minutes. Any wrong code requires a new pairing.
5. Start a game that sends Chroma Link colors or test a Chroma Link animation. The selected zones receive their exact channels, including black. Connected apps see one shared virtual Link output while the bridge is ready. Zone names and pairing codes stay out of the game inventory.

Only a native companion on IPv4 loopback can pair. Any local program can attempt the connection while pairing is open. Ordinary local clients, an explicitly approved browser origin and the animation editor can all contribute colors through the existing game service. Game priority, pause and exclusions still apply. The companion receives selected colors without game titles, device addresses or input events.

Choose **Pause** to release the lights while staying paired, then **Continue** to share again. Losing game colors also requests restoration. To end the run, use **Stop lighting bridge** or the Chroma Link stop button at the top of the window. Hiding or minimizing the window, locking the desktop, sleeping, disabling lighting or changing the game service ends the run. A new connection needs new approval.

Only the companion can verify the lights and restore the previous settings. UnSynapsed reports its reply. If the connection fails, the companion must release the lights on disconnect or after two seconds without a message. Check the lights in the other app whenever a conflict occurs or restoration is unconfirmed. Restore manually only after checking the correct lights and who currently controls them.

## Use your own animations

**Settings > Lighting > Chroma animations** manages a local event library. Choose **New** and a canvas size, or use **Import** to open a version 1 `.chroma` file. You can work offline with game and device lighting turned off. **Play** previews the animation in the app. **Test lights for 10 seconds** sends it to compatible lights when game lighting is enabled.

Choose **Edit** on a saved or imported clip. Paint individual pixels, change the frame duration in milliseconds, and add, duplicate or move frames. **Undo** and **Redo** keep up to 12 steps. **Save changes** replaces only the selected event and device layout. Use **Save as copy** and give the new clip its own event name to keep both.

The file keeps the duration you enter, including values below 33 ms. For playback each frame lasts at least 33 ms. Fast changes can be missed. The optional native player accepts up to 1,024 frames per clip. The editor shows a warning for longer clips and Studio asks before exporting one. To use one of these clips in the native player, shorten it or split it into separate files. The desktop editor still exports every frame.

A [native client](../integrations/chroma/README.md#sending-a-clip-to-the-editor) can offer a single animation while game lighting is on. Close any open clip and select **Receive from** for the client you expect. Apps supply their own names. You have 60 seconds to start and finish the transfer. Only approve a source you trust. The result opens as an unsaved draft. Games cannot read your library or write changes back to the source file.

A game can also use built-in events from the [WYVRN lighting library](https://doc.wyvrn.com/docs/wyvrn-sdk/wyvrn-effects-library/). UnSynapsed draws its own effects. An animation you import takes priority over the built-in effect for the same name and layout. For example, `@Red_Solid_Chroma;hotkeys=W,A,S,D` highlights those four keys. `@ClearHotkeys` reveals the underlying lighting.

Set **Event name** to the exact event the client sends, then choose **Save**. For example, save a keyboard animation and a mouse animation as `Shield_ON`. Sending `Shield_ON` starts both for a game that registered both classes. `Shield_OFF` stops the loop. Use the base name for events with a `_Chroma` suffix. Names are case-sensitive. A game sending only pixel colors does not trigger named events.

A library can hold up to 128 clips and 64 MiB of decoded data. Individual files are limited to 16 MiB, 32,768 frames and an hour. **Export** saves a separate copy. **Remove** requires confirmation. Back up the `game-lighting` folder with your local library. Games cannot pass a file path, start another program or modify that library.

**Chroma Studio** can also import an animation as an editable timeline on a matching layout and export a supported timeline to a `.chroma` file. Studio accepts up to 32 layers and one hour. Use the event library for clips that need more layers. Keep your original Studio backup to preserve layers, names and target choices. The animation format stores colors and timing for one canvas.

Studio samples animated layers at up to 30 frames per second. For a long export, the dialog warns if the frame or file size limit will reduce the rate. Studio preserves layer boundaries and the total duration. If a layer finishes its last repeat early, the exported animation keeps that stop time, including the final pause. Separate color changes by at least 33 ms.

Built-in [WYVRN lighting events](https://doc.wyvrn.com/docs/wyvrn-sdk/wyvrn-effects-library/) use local color interpretations. Key prompts and cooldowns affect lighting only. They do not monitor or press keys. Haptic-only events do not produce an RGB effect.

### Vehicle surfaces

Send `@LeftWheel_Grass` and `@RightWheel_Water` to light the two sides of each canvas independently. A new surface such as `@LeftWheel_Ice_Chroma` replaces the left side. Repeating the same event keeps its timing. Asphalt, Grass, Gravel, Ice, Sand, Snow and Water replace one another on the same side. Mud has its own loop on each side and can show through again after another loop stops.

To leave a surface, send a full frame for the device type or [map an event](#map-events-for-one-game) to **Stop named effect** with the base name, for example `@RightWheel_Water`. **Stop all lighting events** releases both sides and other effects on the selected types. Built-in surface loops also end on pause, loss of the canvas, session expiry or shutdown. If the client reports focus, losing it or going 3.5 seconds without another focus report ends those loops. Clients that never report focus should explicitly stop them when leaving the road or the game.

This is a local interpretation of the [vehicle event table](https://doc.wyvrn.com/docs/wyvrn-sdk/wyvrn-effects-library/#event-reference-vehicles) and [GenericEvent sample](https://github.com/WyvrnOfficial/hapsSamples/blob/2a8e30facc58cf4993fdc79e0c74fb686ba8a2e3/HapticFolders/GenericEvent/Wyvrn.config#L3108-L4020). The table marks 14 commands as stops. The sample also loops their lighting. Its interruption lists disagree on a few entries, so UnSynapsed assumes same-side replacement throughout those 14 commands. This applies only to direct built-in lighting events. Saved clips, mappings, fallbacks and separately authorized finite haptic cues keep their own playback rules.

## Map events for one game

In **Chroma animations**, expand **Game events**. Choose **New** to work offline. When a client is connected, you can start with its title and last event under **Recent events**. Selecting a name only fills in the form. Clients supply these names and any client using the same title can trigger a saved mapping.

1. Enter the exact game title and incoming **Event name**, for example `Effect1`. Omit a final `_Chroma`. Add an alias to match another name in the same game. Names are case-sensitive.
2. Under **Lighting event**, choose or type the name of a saved clip, a built-in effect or its stop event. Select the device types it should affect. Add more actions to use different effects on different types. A name on the right refers directly to a lighting event. It cannot run another mapping.
3. Optionally set a **Fallback event**. UnSynapsed first tries each action, then fills in missing device types independently. A saved fallback takes priority over an inline `fallback` sent by a game. Outside a mapping, an inline fallback can fill the missing types for a local clip as well.
4. **Preview** checks the proposed mapping against all six device types in isolation. It shows which events would run and sends nothing to the lights. **Save** enables it for future events. Editing or removing a mapping stops its existing layers. A replacement starts on the next event.

For example, map `Effect1` to a keyboard clip named `Shield_ON` and use `@Idle_Blue` as the fallback. If you select Keyboard and Mouse, the keyboard plays the local clip and the mouse gets the blue effect. Map a second event to `Shield_OFF` on the keyboard to stop that loop. In a different title, the same `Effect1` can trigger `@Heal`.

Open a session’s **Live lighting details** to check **Last event**, selected actions, fallbacks and any unmatched types. This shows how the host handled a command. Check the current outputs, priority and permissions separately to find out which devices can display the result. An unknown event can be a successful no-op for a native caller.

There is room for 128 mappings, each with up to eight aliases and eight actions. Back up `game-lighting/commands.json` along with the animation library. This independent file is limited to 512 KiB. Older installations can still read the clips. The mapping editor does not load game scripts, vendor configuration files or executable actions.

### Control playback within a game

Open **Playback** on an action. **Automatic** follows the event name. Choose **Play once**, **Loop** or **Play as idle lighting** to override that behavior. For example, use the green idle preset as a loop for a shield. Give it a category such as `defense`. Another event can **Stop category** with the same name to release all matching layers on its selected device types. **Stop named effect** matches a single lighting name. **Stop all lighting events** clears the selected types in this session.

Each device type checks the actions in order. **Only while idle** also runs when nothing is playing. **Only during playback** requires a loop or one-shot. An action blocked by its condition or priority does not trigger a fallback. Preview starts with an empty session.

- Set a **Priority** from 0 to 9. Higher numbers take precedence in the same session. With equal priorities, a one-shot covers the newest loop. Idle lighting shows through once both finish. Application order still controls competition between games.
- Set **Crossfade (ms)** between 0 and 5,000. Fade from the last picture of this session’s previous lighting event, or from black if there was none. Playback starts immediately and the fade lasts at most the length of a one-shot. Key highlights stay on top.
- Use **Block interruptions** to protect a playing alert or loop from other event plays. Explicit stops, direct paint, changes to the library and disconnects can still release it. Always configure a stop for a protected loop.
- For **Play once**, enable **Resume previous effect** to pause earlier event layers. They continue from the same position when the alert ends or is stopped. Each device type can hold up to eight paused one-shots. Leaving it off replaces earlier one-shots and allows underlying loops to keep advancing.

### Show health on keyboard keys

1. Map a game event such as `HealthBar_F3` to **Health bar**. Enter ordered **Key names** such as `F1,F2,F3,F4` and set **Lit keys** to 3. Choose `@Idle_Green` or a local keyboard clip for the color. The first three keys take their colors from the first frame. F4 goes dark.
2. Give each health event its own level. The latest value replaces the previous bar. It covers only the listed keys, up to 22 distinct positions. Ordinary key highlights appear above it.
3. A protected effect, a higher-priority loop or an equal- or higher-priority one-shot hides the bar. Updates can still arrive during an alert. The latest value returns when the alert ends. Use a named stop, a category stop, `@ClearHotkeys` or a direct keyboard paint to clear it.

These local actions respond to lighting events sent by the game. The health bar does not inspect health, player input or game memory.

## Try Reactive lighting in the foreground

This optional effect lets a local app supply a color and fade time. You choose which controls can trigger it and which device lights up. It starts off and each run needs fresh approval. It only works while **Settings > Lighting** is open and UnSynapsed has focus.

1. Start a compatible native client. Look for **Reactive game lighting** and choose its current session. Titles come from the sender. Approve only clients you recognize.
2. Select a direct USB keyboard, keypad or mouse and the keys or buttons that may trigger the effect. For a keyboard or keypad, check the layout in Studio. Choose a single managed USB output in the same workspace. It can be the input device itself. Only eligible devices appear. Receivers and Bluetooth are excluded.
3. Review the session, both devices and the selected controls. Choose **Allow Reactive for this run**. Have the client apply its effect while UnSynapsed stays in focus. When the client owns that output, press a selected control. The whole output or the requested mouse LED lights up and fades to black. Short taps between samples may be missed.
4. Choose **Stop** to end access. Switching windows or pages, losing a device, pausing the client, losing lighting control or ending its session can also end the run. The previous game lighting or normal device lighting can resume.

UnSynapsed checks the selected controls locally for this effect. It keeps no action history and sends the client no keys, mouse input or press notifications. The client cannot supply the controls or approve itself. This feature does not follow input in a background window.

## Game haptics on a USB seat

**Freyja** on its USB receiver (0F45), **Soma Pro** (0F66) and **Soma Sensa HD Haptics** (0F6D) can play short, user-defined sequences of their four existing zone test pulses. Game haptics are off by default. They have separate controls from audio pulses, headset presets and controller vibration. UnSynapsed cannot load Sensa files or reproduce a game's authored waveforms.

1. Enable **Allow Chroma game lighting** and launch a compatible native game. A title comes from the client and cannot establish its identity. Only approve games you recognize.
2. Open the seat’s haptic controls, read its settings and check the intensity of each relevant zone. Set a comfortable device level from 1 to 3 and enable haptics. Keep the window visible.
3. Expand **Game haptics**. Pick a name under **Recent events** to fill in a draft or choose **New**. Enter the exact registered game title and event, for example `Turn_Haptic`. Include the suffix when the sender uses it. The event never inherits an RGB alias, fallback, key list or cooldown. A name ending in `_Chroma` only addresses lighting.
4. Choose the zones in order, up to four pulses, and a delay of 500 to 1,500 ms between pulses. **Maximum device level** and **Maximum zone intensity (%)** are limits on the existing settings. The app skips a pattern that exceeds either limit. It never raises or lowers the seat’s gain.
5. Set **Priority** from 0 to 9. A larger number can interrupt another pattern. Equal numbers favor the game already playing. A different event from that game may take over. Repeating the current event does not restart it. To map a stop, save another event with **Stop this game’s pattern** checked.
6. **Save** stores the pattern locally. Check the exact live session for each game you trust, then choose **Enable for 15 minutes**. Games that do not report window focus stay silent unless you allow them separately. A background report or a gap of 3.5 seconds between focus reports cancels pending pulses. After the game reports focus again, only a new event can start a pattern.

Up to 64 patterns fit in the local seat library. The app checks at most four steps per ten seconds, including muted and rejected steps. A delayed step expires after 250 ms. Sequences expire after six seconds and never queue behind another game. The device ends each individual pulse on its own. **Pulse sent** means the report was sent. There is no readback of motor movement.

Use **Stop game haptics** or the haptics stop button in the window header to cancel pending pulses. Playback requires an unlocked desktop with sleep notifications. Locking the desktop, sleeping, hiding or minimizing the window, unplugging the seat, starting receiver pairing, changing haptic controls or stopping the listener ends playback. A session that disconnects or is paused loses its grant. Starting again requires a new approval.

## Local endpoints for developers

The host runs only when enabled. **Running** lists the available transports.

The optional haptic extension is available to native REST clients with category `game`. Include `"unsynapsed_haptics":1` in registration and check for the same field in the response. The native kit does this for `USC_GAME`. Send the exact name with `POST /event`. An empty name clears only this session’s pending pulses. With focus reporting, send a boolean `foreground` on each heartbeat at least every two seconds. A focus report expires after 3.5 seconds. Neither browser clients nor WebSocket clients can enroll.

| Transport | Address | Availability |
| --- | --- | --- |
| HTTP | `http://127.0.0.1:54235/razer/chromasdk` | Local clients |
| [WebSocket](https://github.com/razerofficial/ChromaCommon/blob/72fccc965bb3ebf3393956a4161237032f3edf85/src/client_ws.js#L20-L21) | `ws://127.0.0.1:13337/razer/chromasdk` | Local native clients, including when TLS is enabled |
| HTTPS | `https://localhost:54236/razer/chromasdk` | Explicit TLS configuration |
| Secure WebSocket | `wss://localhost:13339/razer/chromasdk` | Available alongside the native socket with TLS configured |

A GET on the REST discovery endpoint returns the wire revisions in `version`, `core` and `device`. The provider identifies itself as UnSynapsed. Native HTTP/1.1 clients can use a fixed length or stream a POST or PUT using chunked transfer encoding. Use plain chunks without extensions or trailers. Requests are limited to 2 MiB of JSON.

For REST, POST a JSON registration with a title, a category (`game` or `application`) and a `device_supported` array. Use the returned instance URI for effects and `PUT /heartbeat`. Delete that instance to release it. Stored IDs are private to a session. The host allows up to eight simultaneous registrations. Use `POST /event` on the instance with a JSON body such as `{"name":"Shield_ON"}` for a named event. For WebSocket, send a registration first, then JSON frames with an `endpoint`, `effect` and the corresponding parameters. WebSocket uses direct frames, without the REST effect store.

The host accepts both `{"effect":"CHROMA_STATIC","param":{"color":255}}` and [Colore’s numeric form](https://github.com/chroma-sdk/Colore/blob/db4fdf039b9bada64ede59d590466f48d37bfab6/src/Colore/Serialization/MouseStaticConverter.cs#L52-L57) with `"param":255`. Both mean red. It can also render [older Unity REST effects](https://github.com/tgraupmann/UnityRESTChromaSDK#chroma_breathing) such as breathing, spectrum cycling and wave. UnSynapsed supplies the animation timing.

Native REST clients can offer [foreground Reactive lighting](#try-reactive-lighting-in-the-foreground) by sending `"unsynapsed_reactive":1` at registration and checking for the same field in the reply. Use `{"effect":"CHROMA_REACTIVE","param":{"color":255,"duration":1}}` on a registered keyboard, keypad or mouse route. Durations 1, 2 and 3 fade over 500, 1,500 and 2,000 ms respectively. Storing an effect does not start it. Applying one without a matching current approval returns 50. Browsers and WebSocket clients cannot enroll.

Native requests must omit browser metadata. Some libraries, including Node’s built-in `fetch`, add `Sec-Fetch-Mode` automatically. For a Node-based native client, use `node:http` or `node:https`. For a website, follow the browser steps below.

No LAN connections are accepted. Native software on the same computer can send lighting without a password while the service is enabled. Native queries can report a permitted device type and the number of available units for a public model. They do not expose serial numbers or device paths. The separate [local automation API](local-api.md) has its own controls and permissions.

To enable TLS, set `UNSYNAPSED_CHROMA_TLS_DIR` to an absolute local directory containing `cert.pem` (the chain for localhost) and `key.pem` (the corresponding private key). Keep that directory private. Supply a certificate your client already trusts. UnSynapsed does not install certificates or change the trust store. Invalid material leaves secure endpoints unavailable and prevents a fallback to a plaintext WebSocket. HTTP on the separate discovery port remains local.

Browser access is off by default. With TLS configured, `UNSYNAPSED_CHROMA_WEB_ORIGIN` can allow one exact HTTPS origin, including a nondefault port when needed, with no path or wildcard. Use credential-free JSON requests from that origin. The browser may require additional permission for local connections. Browser sessions cannot query device inventory. Restart the app after changing environment variables.

If the listener cannot start, close other Chroma servers and retry. On Windows, error 10013 can also mean the port is reserved. Leave game lighting off if you only need standalone Studio effects or Ambient.
