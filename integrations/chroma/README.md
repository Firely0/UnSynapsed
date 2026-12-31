# Native game lighting for UnSynapsed

This optional client lets a game or application you develop send live colors to UnSynapsed on Windows, Linux or macOS. It implements a subset of the public Chroma core and Unicode animation interfaces under its own name. You can use it without Razer software.

**The application must opt in.** Link the matching library when you build your application, or explicitly load it from a trusted path in an integration you control. Use the provided C header or bind only the functions your application calls. The [full Unicode loader](https://github.com/WyvrnOfficial/CSDK_ChromaSDK_GameSample/blob/b8b93e912793a7ae39c0376c401cf3936689fff4/Razer/UnicodeChromaAnimationAPI.cpp#L663-L1214) checks for additional symbols at startup, even in a game that only uses a few calls. Games that require that loader, a particular vendor library or a signed runtime still need support from their developers. The client installs no service or driver, changes no system files and does nothing at startup.

## Which clients can initialize?

| Client or requirement | Windows x64 and Win32 | Linux x64 | macOS arm64 and x86_64 |
| --- | --- | --- | --- |
| Cooperative C client built with this kit | Direct core calls | Direct core calls | Direct core calls |
| Cooperative C++20 client loading selected calls | Check profiles below | Check profiles below | Check profiles below |
| Named events through the Unicode core | Three calls in `plugin-events` | Same | Same |
| Desktop window notifications | Register your own window | Poll status | Poll status |
| Full Unicode reference loader pinned above | Fails required export check | Same missing exports | Same missing exports |
| Game requiring Razer-signed libraries, cloud streaming or vendor lifecycle calls | Unsupported | Unsupported | Unsupported |
| REST or WebSocket application | Connect to the host directly | Same | Same |

The compiler and library must agree on architecture, calling convention and parameter layouts. The full reference loader checks 552 names and encounters `PluginCoreStreamBroadcast` as the first missing entry. The 13 cloud methods, two SDK unload methods and the unsized memory reader are intentionally absent. Use `USC_OpenAnimationBytes` when the length is known. Export counts alone cannot establish game compatibility.

## Check the calls you use

The optional [C++20 loader](UnSynapsedChromaLoader.h) takes your application's resolver for one trusted, already-loaded module. Keep the module open until all calls finish, including cleanup. The [probe example](probe.cpp) loads only the absolute path you provide and checks the installed library without opening a host session. Loading an executable library runs its initialization code, so use only your own trusted kit.

```sh
chroma-probe "/absolute/path/to/libUnSynapsedChroma.so"
```

On Windows run `chroma-probe.exe` with the path to the matching DLL. On macOS pass the path to the dylib. The probe prints `ready` for a complete group of symbols, the first missing function, or an unavailable platform feature. Exit codes are 0 for all applicable groups present, 1 for a missing call and 2 for a file or loader error. A client can proceed with any complete group it needs.

| Profile | Calls checked alongside initialization and cleanup |
| --- | --- |
| status | Priority and device counts |
| classes, plugin-classes | All six class effects, selection and deletion |
| model | GUID query, generic effect, selection and deletion |
| events, plugin-events | Named event in the respective API |
| notifications | Windows registration and removal |
| files, bytes | Open, loop, check, stop and close. The bounded reader also checks frame count. |
| frames | Create, edit and play the keyboard example |
| labels | Explicit session, selected public events and indexed local playback |
| numeric | Script initialization status, play, stop and close by name |

This example checks the three calls it needs to send a public event after the user enables lighting. A missing cleanup function also disables the workflow.

```cpp
#include "UnSynapsedChromaLoader.h"

template<class Resolve>
USC_Result SendCue(Resolve resolve, bool enabled, const USC_AppInfo& app) {
    using namespace unsynapsed::chroma;
    if (!enabled) return USC_SERVICE_NOT_ACTIVE;
    const auto client = Bindings::load(resolve);
    if (!client.check(Profile::plugin_events)) return USC_NOT_SUPPORTED;
    USC_Result result = client.PluginCoreInitSDK(&app);
    if (result != USC_SUCCESS) return result;
    result = client.PluginCoreSetEventName(USC_TEXT("@Idle_Red"));
    const auto closed = client.PluginCoreUnInit();
    return result == USC_SUCCESS ? closed : result;
}
```

The loader resolves pointers and reports availability. It makes no registration request and supplies no replacement for an absent call. Keep one session open for repeated events. Check the return value of initialization and every operation. A device can still be unavailable, blocked or unsupported after initialization.

### Start a client that mixes names and files

[LabelSession](UnSynapsedChromaLoader.h) is an optional startup adapter. Keep it on one lighting thread, with the module loaded throughout its lifetime. Supply a user-controlled switch and a list of reviewed public labels. The list defaults to empty. Each entry must be an exact event name of 1–128 Unicode characters. The adapter refuses paths, filenames, event options, control characters and leading or trailing whitespace. Use a separate explicit `SetEventName` call for options. The adapter checks all entries before registering and accepts up to 256.

```cpp
using namespace unsynapsed::chroma;
// api is the Bindings instance for your module. Use your own public title.
USC_AppInfo app{USC_TEXT("My lighting example"), {}, {}, USC_SUPPORT_ALL, USC_GAME};
LabelSession player(api);
const auto started = player.start(user_enabled_lighting, app, {USC_TEXT("@Idle_Red")});
if (started == USC_SUCCESS) {
    const auto cue = player.play(USC_TEXT("@Idle_Red"), false);
    const auto local = player.play(USC_TEXT("intro.chroma"), true);
    // Use cue.status and local.status. Keep the session alive during playback.
    player.close();
}
```

On each call, `event_requested` reports an explicit event attempt and `clip` gives the local animation ID or −1. The adapter sends an event only for an exact match, then uses indexed playback for an open clip or trusted local file. Even if another call enables global forwarding, playing a file through the adapter sends only its colors. A private label with no matching clip returns 1168. An accepted event can still lack a mapping on the host. Avoid mixing independent session owners in one process.

Disabled startup returns 1062 without contacting the host. Before startup or after cleanup the adapter returns 5023. Duplicate initialization returns 1247 and leaves the current session alone. Call `close` after successful startup to check cleanup errors. Destruction also closes a session this instance owns. Every startup resets the list.

Outside the adapter, call `InitSDK` or the corresponding plugin initializer yourself. There is no automatic registration. Before initialization, `PluginGetLibraryLoadedState` returns 5023, `PluginOpenAnimation` returns −1 and `PluginPlayAnimationName` sends nothing. The default client keeps forwarding off. Use `SetEventName` to request an event directly.

## Try the sample

1. In UnSynapsed, open **Settings > Lighting**. Enable **Manage device lighting** for the app and the devices you want to use. Turn on **Allow Chroma game lighting** and leave UnSynapsed running.
2. Build the sample from a checkout or staged kit below. Run `chroma-sample` without arguments to check session priority and keyboard availability without sending colors. Windows builds the executable in the configuration folder, usually `Release`.
3. To try lighting, choose one of the following options. Each example runs for three seconds and closes its session.

| Example | What it requests |
| --- | --- |
| `chroma-sample --demo` | Store and display a black keyboard with a green W. |
| `chroma-sample --hotkeys` | Highlight W, A, S and D in green with a named event. |
| `chroma-sample --animate` | Alternate between two colors on W using in-memory frames. |
| `chroma-sample --play "animations/intro.chroma"` | Loop a local version 1 animation you supply. |

The result depends on the device, its layout and other lighting controls. A successful request means the host accepted it. No effect is saved to an onboard profile.

[The example](sample.cpp) uses the [public C header](UnSynapsedChroma.h). Once linked into a game, run these synchronous calls on a lighting thread to keep the render loop responsive.

## Build from a checkout

Use CMake 3.20 or newer and a C++20 compiler. The tests use Python 3.9 or newer with its standard library. The client has no Python dependency. Run the commands from the repository root.

### Windows

Use Visual Studio 2022 or newer with the C++ desktop tools and a Windows SDK. Match the architecture of the **calling process**. The 32-bit and 64-bit builds expose the same undecorated C names and use `__cdecl` on x86. The MSVC runtime is statically linked.

```powershell
foreach ($arch in 'x64', 'Win32') {
    $build = "target/chroma-$arch"
    cmake -S integrations/chroma -B $build -A $arch -DBUILD_TESTING=ON
    cmake --build $build --config Release
    ctest --test-dir $build -C Release --output-on-failure
    cmake --install $build --config Release --prefix "$PWD/target/chroma-sdk/$arch"
}
```

The x64 build produces `UnSynapsedChroma64.dll` and its `.lib` import library. Win32 produces `UnSynapsedChroma.dll` and its own `.lib`. Use the import library at link time and deploy the matching DLL with your application.

### Linux and macOS

Use a recent GCC or Clang toolchain with C++20 standard library support. Build for the same CPU architecture as your application.

The Mac library bundled in both portable archives targets macOS 11 and later. It includes Intel and Apple Silicon code. To build the same universal library from source, add `-DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 -DCMAKE_OSX_ARCHITECTURES="arm64;x86_64"` to the first CMake command.

```sh
cmake -S integrations/chroma -B target/chroma -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=ON
cmake --build target/chroma --config Release
ctest --test-dir target/chroma -C Release --output-on-failure
cmake --install target/chroma --config Release --prefix "$PWD/target/chroma-sdk"
```

Link with `libUnSynapsedChroma.so` on Linux or `libUnSynapsedChroma.dylib` on macOS. These builds use the platform's native C calling convention. Text is UTF-16 on all platforms. Use `USC_TEXT("Example")` for literals, since Unix `wchar_t` is typically 32 bits.

The install step stages files in the named output directory. It includes both example sources and headers, omitting example executables and test targets. Omit `-DBUILD_TESTING=ON` and the `ctest` step for a build without test dependencies. The tests run against two private HTTP listeners on ephemeral loopback ports and do not start UnSynapsed or open devices.

## Build the sample from the staged kit

Run one of these commands in the directory containing `sample.cpp`, `UnSynapsedChroma.h` and the matching library. On Windows use a Visual Studio developer prompt for the target architecture.

```bat
rem Windows x64
cl /std:c++20 /EHsc sample.cpp UnSynapsedChroma64.lib /Fe:chroma-sample.exe

rem Windows Win32
cl /std:c++20 /EHsc sample.cpp UnSynapsedChroma.lib /Fe:chroma-sample.exe
```

```sh
# Linux
c++ -std=c++20 -pthread sample.cpp -L. -lUnSynapsedChroma -Wl,-rpath,'$ORIGIN' -o chroma-sample

# macOS
c++ -std=c++20 sample.cpp -L. -lUnSynapsedChroma -Wl,-rpath,@loader_path -o chroma-sample
```

Build the standalone probe from the same directory with `cl /std:c++20 /EHsc probe.cpp /Fe:chroma-probe.exe` on Windows or `c++ -std=c++20 probe.cpp -o chroma-probe` on macOS. Linux also needs `-ldl`.

## Integrate a client

- Start one session with `InitSDK(&app)`. Zero-initialize `USC_AppInfo`, set a nonempty, NUL-terminated title, OR the desired `USC_SUPPORT_*` flags into `supported`, and choose `USC_GAME` or `USC_APPLICATION`. The first 64 Unicode characters of the title identify the client in Settings. The optional `Init()` shortcut registers all six classes under the generic title “UnSynapsed native game” at game priority.
- `IsActive(&active)` reports priority for at least one registered class. For `IsConnected(&device)`, set `device.type` to a `USC_DEVICE_*` selector. On success, `device.connected` holds the number of visible devices of that type. Use `USC_DEVICE_ALL` for the total. Device selectors and registration flags have different numeric values.
- `QueryDevice(model, &info)` fills both fields of `USC_DeviceInfo`. It reports the public model’s device type and the number of matching devices available to UnSynapsed. A count of zero is valid. This call only queries registered classes and does not change any lights.
- Pass a null output ID to any `Create*Effect` call to display the frame immediately. Pass a writable `USC_Guid*` to store it for `SetEffect(id)`. `DeleteEffect(id)` drops the stored ID. It leaves the current frame visible. IDs belong to the session. A `USC_NONE` frame displays black.
- `SetEventName(USC_TEXT("@Idle_Red"))` sends a named lighting event to the host. Use 1–128 Unicode characters. A [well-formed event without a mapping](https://doc.wyvrn.com/docs/wyvrn-sdk/wyvrn-effects-library/#event-naming-conventions) returns success and leaves lighting alone. This includes haptic-only events. A null pointer, a path separator in the event name or malformed options return 87. Users can map an event to different local lighting actions by exact registered title. A configured fallback takes precedence over the client’s inline fallback. Each selected class resolves independently. The host shows the latest decision for each registration in **Live lighting details**.
- Native games negotiate optional haptic event routing with `unsynapsed_haptics: 1` on registration. The player must also save an exact title and event pattern for a USB seat and explicitly select the live session in UnSynapsed. Success indicates request handling only. The host does not report a device, gain, playback permission or motor status to the game.
- During a live session, `SetEventName(USC_TEXT(""))` sends the [WYVRN stop-haptics signal](https://doc.wyvrn.com/docs/wyvrn-sdk/cpp/#set-event-name) if the host negotiated that extension. It cancels this session’s pending pulses and leaves lights and hotkeys unchanged. On older hosts it remains a local no-op.
- Call `UnInit()` once after every successful initialization, **before unloading the library**. It stops the heartbeat, releases the session and joins the worker, even if the host has gone away. The worker holds a library reference until cleanup, so unloading alone can leave a session running. Never initialize or stop it from a loader callback such as `DllMain`.

The core functions return zero on success. Useful status codes include 8 for capacity, 13 for an invalid reply, 50 for an unsupported operation, 87 for bad parameters, 1062 for an unavailable host, 1168 for a missing effect, 1235 for a timeout, 1247 for repeated initialization, 4319 for an unavailable device and 5023 for calls outside a session. After losing a session, close it and initialize again when ready. Recreate stored effects. The client does not automatically reconnect or resubmit frames.

### Wire compatibility

| Client | Apply immediately | Store and select | Failure cases covered by the local tests |
| --- | --- | --- | --- |
| REST v4 | `PUT` on the class, `devid=` model or Desktop | `POST` to the same endpoint, then `PUT /effect` with the returned ID | Bad plane, missing class registration or Reactive without negotiation returns 87. A deleted ID returns 1168. HTTP 200 alone does not indicate success. |
| WebSocket v4 | `endpoint` with class or model GUID, `devid=` for Desktop | Unavailable | Sending `effect` as the endpoint returns 87. The same color, key masks and class restrictions apply as on REST. |
| Unity REST path form | Bare color or plane with the operation in the path | Same path plus REST ID operations | Endpoint names and accepted shapes are specific to the operation. |
| Native core and Unicode facade | Class constants or the host’s supported model GUIDs, including the older v3.4 set | Pass an output ID, then call `SetEffect` | Unsupported effect constants return 50. An unregistered class returns 87. The core takes an ID by value and the facade takes a pointer. |

Use the constants in the bundled header for the client’s revision. For example, registration bit 4 selects a headset. Query selector 4 counts mouse mats. Query selector 3 counts headsets, 6 counts systems and 7 counts speakers. Disconnecting a device changes the reported count. A stored ID remains available to the same live session. User permissions and the current device inventory independently determine which lights can display it.

### Effect data

Use unsigned 32-bit colors in `0x00BBGGRR` order, with red in the low byte. Arrays are contiguous and row-major. Pass a valid pointer to the entire object specified for the effect, or null for `USC_NONE`. All input and output buffers must remain valid until the call returns.

| Function | Static input | Custom input |
| --- | --- | --- |
| `CreateKeyboardEffect` | One color | `CUSTOM` uses 6 × 22 colors. `CUSTOM_KEY` takes `USC_KeyboardKeys`. `CUSTOM2` takes `USC_KeyboardExtended` with 8 × 24 colors. Both key planes are 6 × 22. Set bit 24 to override a key, including black. |
| `CreateMouseEffect` | `STATIC2` takes one color. Legacy `STATIC` takes `USC_MouseStatic` with a single LED selector or `USC_MOUSE_ALL_LEDS`. | `CUSTOM` uses 30 colors. `CUSTOM2` uses 9 × 7. |
| `CreateHeadsetEffect` | One color | 5 colors |
| `CreateMousepadEffect` | One color | 15 colors for `CUSTOM`, 20 for `CUSTOM2` |
| `CreateKeypadEffect` | One color | 4 × 5 colors |
| `CreateChromaLinkEffect` | One color | 5 colors |
| `CreateEffect` with a supported model GUID | `USC_GenericStatic` | `USC_GenericCustom` with a padded 30 × 30 plane. For both structs, set `size` to the struct size and `param` to zero. |
| `CreateEffect` with virtual Desktop GUID `EB96AB11-E327-4BC0-B3E3-862BBB963B5D` | One color | 19 × 37 colors |

Use the class-specific constants in the header. Effect numbers differ across classes. The host determines which model GUIDs have a routing rule. Reserved effect IDs remain unsupported.

### Older games and lighting effects

UnSynapsed renders these [legacy patterns](https://assets.razerzone.com/dev_portal/C%2B%2B/en/_rz_chroma_s_d_k_types_8h_source.html) locally at the lighting route’s frame rate. Timing and colors can differ from the original runtime. The clock starts when you apply the effect. Reusing a stored ID restarts it.

| Class | `BREATHING` | `WAVE` | `SPECTRUMCYCLING` |
| --- | --- | --- | --- |
| Keyboard, mouse mat, keypad | `USC_Breathing` with type 1 for two colors or 2 for random colors | Pointer to a `uint32_t` set to `USC_LEFT_TO_RIGHT` or `USC_RIGHT_TO_LEFT` | Null |
| Mouse | `USC_MouseBreathing` with type 1 for a single color, 2 for a pair or 3 for random colors | Pointer to a `uint32_t` set to `USC_MOUSE_FRONT_TO_BACK` or `USC_MOUSE_BACK_TO_FRONT` | Pointer to a `uint32_t` LED selector or null for all LEDs |
| Headset | Pointer to one color | Unavailable | Null |

Mouse `BLINKING` uses `USC_MouseStatic`. Mouse `NONE` accepts the same selector as spectrum cycling. Selectors 1, 2 and 3 address the wheel, logo and backlight. The left strip uses 4–10 and the right strip uses 11–17. Physical zones depend on the mouse.

Give the session a full mouse frame first, for example with `USC_MOUSE_STATIC2`. A single-LED change patches that session’s current frame and its model overrides at application time. It leaves other LEDs alone. With no class frame, an immediate call or `SetEffect` returns 50 and leaves all lights unchanged. A new full frame replaces previous partial changes. The client uses an explicit `USC_MOUSE_LED` host message so older servers reject partial changes safely.

### Reactive lighting with foreground approval

The kit offers `unsynapsed_reactive` version 1 when registering a keyboard, keypad or mouse. The host must acknowledge this extension for a Reactive call. The user must separately [approve this live registration](../../docs/game-lighting.md#try-reactive-lighting-in-the-foreground), choose the controls and one eligible direct USB output, and keep UnSynapsed focused on the lighting settings. No key, button, input device or action history is sent to the client. The extension is unavailable over WebSocket or from a browser.

| Function | Effect | Data |
| --- | --- | --- |
| `CreateKeyboardEffect` | `USC_KEYBOARD_REACTIVE` | `USC_Reactive` |
| `CreateKeypadEffect` | `USC_KEYPAD_REACTIVE` | `USC_Reactive` |
| `CreateMouseEffect` | `USC_MOUSE_REACTIVE` | `USC_MouseReactive` with `USC_MOUSE_ALL_LEDS` or one of the LED selectors above |
| `CreateEffect` for one supported model in these classes | `USC_GENERIC_REACTIVE` | `USC_GenericReactive` with `size` set to the struct size and `param` set to zero |

Use `USC_DURATION_SHORT`, `USC_DURATION_MEDIUM` or `USC_DURATION_LONG` and a 24-bit color. The corresponding core facade calls accept the same data. Desktop and the flat color-array facade do not accept Reactive. A successful store has no playback authority. Immediate application and `SetEffect` return 50 without a matching live grant. An older host also causes the kit to return 50. A denied request does not replace the previous lighting.

The worker lights the approved output on a selected press and fades to black over 500, 1,500 or 2,000 ms. The mouse LED form requires this session's own class frame and preserves other positions. Physical LED placement and sample timing depend on the device. The worker may miss short taps. A competing paint, focus loss, pause, device change or disconnect can end the grant. Approval never follows a title to another session.

### Windows notifications

After initialization, call `RegisterEventNotification(hwnd)` with a window owned by your process. The client posts [Chroma notifications](https://assets.razerzone.com/dev_portal/docs/_rz_chroma_s_d_k_8h.html) to that window. Handle `USC_WM_CHROMA_EVENT` (`WM_APP + 0x2000`) in its message loop. Each message has a flag in `wParam` and its value (0 or 1) in `lParam`.

| `wParam` | Meaning when `lParam` is 1 |
| --- | --- |
| `USC_EVENT_SUPPORT` (1) | The host supports the current session. |
| `USC_EVENT_ACCESS` (2) | This client has lighting priority on at least one connected, eligible device. |
| `USC_EVENT_ENABLED` (3) | The user has not paused this application in UnSynapsed. |

Registration posts all three flags. The worker then checks status with each heartbeat, roughly every two seconds, and posts changes. Brief transitions can go unreported. If the session is lost, the worker tries to post support 0 and withdraw any outstanding access grant. Normal shutdown sends no loss notification.

Register only one window at a time. The client rejects broadcast, invalid and other-process handles. It uses a temporary window property to detect handle reuse. Call `UnregisterEventNotification()` before destroying the window. This removes the property and stops new posts. Messages already in the queue can still arrive. `UnInit()` also drops the registration.

An older host without the status fields returns 50 on registration. Linux and macOS return 50 for both notification calls during a session. Poll `IsActive` and `IsConnected` for separate priority and availability checks on any platform. Those checks can refer to different devices, so both can succeed without a grant on a connected device.

### Model queries

Pass a [public device GUID](https://assets.razerzone.com/dev_portal/REST/html/_rz_chroma_s_d_k_defines_8h_source.html) to `QueryDevice` or `PluginCoreQueryDevice`. Both calls return a 32-bit unsigned count in `connected`. The host combines matching connections for the specified model. The result contains no serial number, device path or identifier for an individual unit.

| Returned type | Required registration |
| --- | --- |
| `USC_DEVICE_KEYBOARD` or `USC_DEVICE_SYSTEM` (Blade) | `USC_SUPPORT_KEYBOARD` |
| `USC_DEVICE_MOUSE` | `USC_SUPPORT_MOUSE` |
| `USC_DEVICE_HEADSET` or `USC_DEVICE_SPEAKER` (Nommo) | `USC_SUPPORT_HEADSET` |
| `USC_DEVICE_MOUSEPAD` | `USC_SUPPORT_MOUSEPAD` |
| `USC_DEVICE_KEYPAD` | `USC_SUPPORT_KEYPAD` |
| `USC_DEVICE_ACCESSORY` (also named `USC_DEVICE_LINK`) | `USC_SUPPORT_LINK` |

The [Chroma HDK](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/Cpp_UnitTests/UnitTest.cpp#L706-L768) uses the `CHROMABOX` GUID (`BB2E9C9B-B0D2-461A-BA52-230B5D6C3609`). Register `USC_SUPPORT_LINK` and query that GUID for the number of connected HDK controllers. The returned type is `USC_DEVICE_ACCESSORY`.

For a custom HDK effect, put the four strips in rows 0–3, columns 0–15 of the padded 30 × 30 plane. Leave the other entries zero. When the original HDK confirms its RGB layout, custom mode and connected strip lengths, UnSynapsed sends only the active LEDs in each row. With zone playback, it blends the lit pixels per strip for four zones or across the image for a shared zone. A class-wide `CreateChromaLinkEffect` still uses five colors.

The virtual Desktop returns 50 for a model query. An unknown GUID or an unregistered class returns 87. A successful query for a disconnected model returns a count of zero. On failure, both fields retain their previous values.

`IsConnected` and `PluginCoreIsConnected` accept [all eight device types and the combined selector](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/Cpp_UnitTests/UnitTest.cpp#L2630-L2652). Both leave the selector unchanged. The host counts only registered, allowed lighting classes. Use `USC_DEVICE_SYSTEM` for Blade laptops and `USC_DEVICE_SPEAKER` for Nommo and Leviathan speakers. Models that use the Chroma Link canvas need `USC_SUPPORT_LINK` at registration. Dedicated routes and virtual streams that report only presence contribute one additional entry per class.

Older hosts that report only class presence return 0 or 1 in `connected` and status 50 for system and speaker queries.

## Named events and hotkeys

The Unicode `PluginCore*` calls use the same parameters and status codes as their core counterparts. Remove the `PluginCore` prefix to find the equivalent function above.

| Purpose | Unicode aliases |
| --- | --- |
| Session | `PluginCoreInit`, `PluginCoreInitSDK`, `PluginCoreUnInit` |
| Status | `PluginCoreIsActive`, `PluginCoreIsConnected`, `PluginCoreQueryDevice` |
| Events | `PluginCoreSetEventName` |
| Effects | `PluginCoreCreateEffect`, `PluginCoreSetEffect`, `PluginCoreDeleteEffect` |
| Device classes | `PluginCoreCreateKeyboardEffect`, `PluginCoreCreateMouseEffect`, `PluginCoreCreateHeadsetEffect`, `PluginCoreCreateMousepadEffect`, `PluginCoreCreateKeypadEffect`, `PluginCoreCreateChromaLinkEffect` |

A game that uses only events can link three functions. The following C example highlights four keys. Call the last function when the game releases lighting. The [sample](sample.cpp) also demonstrates clearing highlights with `@ClearHotkeys`.

```c
#include "UnSynapsedChroma.h"

USC_Result start_lighting(void) {
    USC_AppInfo app = {0};
    const USC_Char title[] = USC_TEXT("My game");
    for (size_t i = 0; i < sizeof title / sizeof *title; ++i) app.title[i] = title[i];
    app.supported = USC_SUPPORT_KEYBOARD;
    app.category = USC_GAME;
    return PluginCoreInitSDK(&app);
}

USC_Result highlight_movement_keys(void) {
    return PluginCoreSetEventName(USC_TEXT("@Idle_Green;hotkeys=W,A,S,D"));
}

USC_Result stop_lighting(void) {
    return PluginCoreUnInit();
}
```

Initialize once, check the result and send events only after success. Send the full event name as a UTF-16 string, including any `fallback`, `hotkeys` or `hotkey_cooldown` options. They count toward the 128-character limit. The host resolves lighting events using the configured mappings and built-in effects. The client never treats an event name as a file path and performs no haptic or audio processing.

To highlight four keys without a clip, send `PluginCoreSetEventName(USC_TEXT("@Red_Solid_Chroma;hotkeys=W,A,S,D"))`. A black highlight (`@Idle_Black`) hides the underlying color. `@ClearHotkeys` reveals it again.

The default client keeps clip names private. After initialization, call `PluginUseForwardChromaEvents(true)` if your `PluginPlayAnimationName` labels also serve as public events. Each call can then trigger the local event library, even when there is no open clip. An unsupported event does not cancel local playback. The client skips labels containing a period, slash, backslash or colon. Use `SetEventName` for explicit events. Call `PluginUseForwardChromaEvents(false)` to stop forwarding. Starting a new session resets this choice.

## Runtime and animation calls

`PluginInit`, `PluginInitSDK` and `PluginUninit` use the same session as `Init`, `InitSDK` and `UnInit`. Choose one pair. No other calls initialize a session. `PluginIsPlatformSupported` reports that the library is callable. `PluginIsInitialized` reports a live local session and becomes false after a detected transport failure. Close the session even then.

[`PluginUninit`](https://github.com/WyvrnOfficial/CSDK_ChromaSDK_GameSample/blob/b8b93e912793a7ae39c0376c401cf3936689fff4/Razer/UnicodeChromaAnimationAPI.h#L2685-L2689) returns 0 on success and −1 on failure. The core calls `UnInit` and `PluginCoreUnInit` report the specific status code. In foreign-function bindings, use a one-byte boolean for `bool` and a four-byte integer for `USC_Bool`.

`PluginGetLibraryLoadedState` and `PluginGetLibraryLoadedStateD` return 0 for a live session, 5023 before initialization or after shutdown, and 1062 after detecting a lost session. They only describe this client.

For diagnostics, pass a `USC_LogCallback` to `PluginSetLogDelegate`. It receives short UTF-16 messages for session startup, shutdown and export failures, synchronously on the calling thread. Keep it brief and copy any text you need. Pass `NULL` before freeing the callback or unloading the library. Nested diagnostics are suppressed. No log file is written.

### Runtime device selectors

Use these selectors with the `Plugin*` convenience calls and animations. They differ from `USC_DEVICE_*` query selectors and `USC_SUPPORT_*` registration flags.

| Type | Device | Color layout |
| --- | --- | --- |
| `USC_1D` | `USC_1D_LINK` | 5 |
| `USC_1D` | `USC_1D_HEADSET` | 5 |
| `USC_1D` | `USC_1D_MOUSEPAD` | 15 |
| `USC_2D` | `USC_2D_KEYBOARD` | 6 × 22 |
| `USC_2D` | `USC_2D_KEYPAD` | 4 × 5 |
| `USC_2D` | `USC_2D_MOUSE` | 9 × 7 |
| `USC_2D` | `USC_2D_KEYBOARD_EXTENDED` | 8 × 24 |

- `PluginGetMaxLeds(device)` gives the size for a 1D device. Use `PluginGetMaxRow(device)` × `PluginGetMaxColumn(device)` for a 2D device. `PluginGetRGB(r, g, b)` packs three channels from 0 to 255. Invalid arguments return −1.
- `PluginSetEffectCustom1D` and `PluginSetEffectCustom2D` immediately display an array of 32-bit integers in the layout above. `PluginSetEffectKeyboardCustom2D` requires a keyboard and a second array of 132 key overrides. A set bit 24 makes an override active.
- `PluginSetStaticColor` and `PluginStaticColor` fill one device class. `PluginClearAnimationType` sets it to black. `PluginSetStaticColorAll`, `PluginStaticColorAll` and `PluginClearAll` use the virtual Desktop to address all registered classes. These calls return no status. Use the corresponding core calls to check for errors.
- `PluginCreateEffect` takes a GUID, an effect, a flat color buffer, its element count and an optional output ID. Supply 0 elements for `USC_NONE`, 1 for `USC_GENERIC_STATIC`, or 703 (Desktop) or 900 (physical model) for `USC_GENERIC_CUSTOM`. `PluginSetEffect` and `PluginDeleteEffect` take an ID **pointer**. The core and `PluginCore*` equivalents take the GUID **by value**.

### Playing a .chroma file

After initialization, open a [version 1 file](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/README.md#file-format) for a device class you registered. The same integer IDs, playback controls and editing functions work with file and in-memory animations.

```c
int start_intro(void) {
    int id = PluginOpenAnimation(USC_TEXT("animations/intro.chroma"));
    if (id < 0) return -1;
    if (PluginPlayAnimation(id) < 0) {
        PluginCloseAnimation(id);
        return -1;
    }
    return id;
}

void leave_intro(int id) {
    if (id >= 0) PluginCloseAnimation(id);
}
```

- `PluginOpenAnimation(path)`, `PluginGetAnimation(path)` and `PluginGetAnimationD(path)` first look for an exact, case-sensitive match in the session. An open clip keeps its ID and edits, even if a file has the same name. Otherwise the call reads the local `.chroma` file synchronously and returns the new ID or −1 on failure. Close the clip before requesting a fresh copy from disk.
- For packaged data, use `USC_OpenAnimationBytes(data, byte_count, name)`. This UnSynapsed extension copies the decoded frames before returning and never opens a file. Use a unique name or pass `NULL` for an anonymous animation. The client omits the unsized `PluginOpenAnimationFromMemory` interface.
- To check whether a clip is open without reading a file, use `PluginGetFrameCountName(name)`. It returns −1 if the name is absent. `PluginGetAnimationName(id)` returns an empty string for unknown or anonymous IDs. Copy its result before another name query on the same thread, thread exit or library unload. Paths and names must be NUL-terminated UTF-16 strings of 1–1,023 code units.
- `PluginLoadAnimationName`, `PluginPlayAnimationName`, `PluginPlayAnimationFrameName`, `PluginPreviewFrameName` and `PluginSetIdleAnimationName` can open a file on first use. Other named animation controls only act on open animations. `PluginUnloadAnimationName` keeps the editable frames in memory. `PluginCloseAnimationName` releases them.

Use application-controlled paths in trusted local directories. Relative paths start in your process's current working directory. The client never changes it or searches a game installation. The loader accepts regular `.chroma` files with relative or absolute paths and rejects parent traversal (`..`) and symbolic links. Windows also rejects UNC paths, mapped network drives, reparse points and alternate streams. On Unix, choose a local filesystem. Use the byte API with indexed playback if your application manages storage or accepts untrusted names. File playback sends color frames to the host. File playback keeps paths and source bytes in the client. A separate editor transfer requires explicit approval. Named event forwarding is optional.

The loader accepts the seven layouts above, up to 1,024 frames, 790,538 bytes and one hour per file. It requires an exact byte count, 24-bit colors and finite, nonnegative frame durations. Queries and exports preserve source timing, including a 10 ms sample. Each frame counts for at least 33 ms in the one-hour file budget. The automatic player schedules updates at most 30 times per second. Version 1 files have one color plane and no key overrides. The session limits below apply to all open animations.

### Sending a clip to the editor

The [editor calls](https://github.com/WyvrnOfficial/CSDK_ChromaSDK_GameSample/blob/b8b93e912793a7ae39c0376c401cf3936689fff4/Razer/UnicodeChromaAnimationAPI.h#L1507-L1515) use the running UnSynapsed window. Initialize the client and ask the user to select **Receive from** for your app in **Settings > Lighting > Chroma animations**. The client checks for a one-time grant before opening a path. The user has 60 seconds to receive a complete clip. Ending the client session, hiding the window or leaving the page cancels a pending transfer.

- Call `PluginOpenEditorDialog(path)` with a trusted local file. `PluginOpenEditorDialogAndPlay(path)` also previews the animation on screen. Both return 0 when the host accepts the clip, or −1 on failure. They leave lights and client playback unchanged.
- The transfer sends one validated version 1 file over loopback without its name or path. Editor imports support up to 16 MiB, 32,768 frames and one hour, even when the file exceeds the client's playback limits. The layout must match a registered device class.
- `PluginIsDialogOpen()` reports whether the session still has an accepted clip open. The three `D` adapters are also available. The game cannot retrieve edits, choose a destination or overwrite a file. The user can save to the local event library or export a separate file.

### Saving a .chroma file

Use `PluginCreateAnimation(path, type, device)` for a **new** file containing one blank frame. `PluginSaveAnimation(id, path)` and `PluginSaveAnimationName(openName, path)` save a snapshot. They return the clip ID or −1. Saving does not rename the open clip, reset playback or modify its working frames.

- Supply a trusted local directory that already exists. Use a new destination when editing an imported file. A clip can replace only its **own latest unchanged export**. Opening a file, copying an animation or reusing a name after closing it gives no permission to overwrite a file.
- The client stages a complete file before publishing it. On Linux and macOS, the destination filesystem must support hard links. Coordinate separate applications writing the same path. Checking the existing file and replacing it are separate operations.
- Version 1 stores a single color plane. Export bakes enabled keyboard overrides into their mapped cells, including explicit black. The outer border of extended keyboards stays intact. The file retains the requested frame duration. The one-hour budget counts each frame for at least 33 ms, as on import.

### Playing a set across devices

After initialization, pass a shared path prefix without the device suffix or extension. For example, `animations/Shield` can play `animations/Shield_Keyboard.chroma` and `animations/Shield_Mouse.chroma` together. Use the [documented naming convention](https://doc.wyvrn.com/docs/chroma-sdk/chroma-cpp-sdk/#play-chroma-animation) with any subset of `_ChromaLink`, `_Headset`, `_Keyboard`, `_Keypad`, `_Mouse` and `_Mousepad`. The keyboard file can contain either keyboard layout.

```c
void start_shield(void) {
    const USC_Char *base = USC_TEXT("animations/Shield");
    PluginLoadComposite(base);       // Optional preparation
    PluginPlayComposite(base, true); // Loop each member
}

void leave_shield(void) {
    PluginCloseComposite(USC_TEXT("animations/Shield"));
}
```

- Load and play reuse exact open names, including clips supplied by `USC_OpenAnimationBytes`. For each missing name in a registered class, they try the corresponding file. An absent file is fine. If any present member is unreadable, malformed, targets the wrong class or exceeds the shared limits, no member starts and newly opened IDs are discarded.
- `PluginPlayComposite` sends the first frames in sequence. Each member then follows its own timing. The host accepts one class at a time. If a request fails, newly started playback in that set stops. An earlier frame may already be visible. These calls return no status. Use `PluginGetFrameCountName` and `PluginIsPlayingName` to inspect individual members without opening missing clips.
- `PluginStopComposite` stops foreground playback for that set. `PluginUnloadComposite` also releases prepared frames. `PluginCloseComposite` frees the members so you can reload changed files. These three calls never open files. An unrelated animation that took over a class keeps playing.

### Idle playback

Select one animation per class with `PluginSetIdleAnimation(id)` or `PluginSetIdleAnimationName(path)`. Idle playback starts disabled. After initialization, the following example enables it for the keyboard.

```c
void enable_keyboard_idle(void) {
    PluginSetIdleAnimationName(USC_TEXT("animations/Menu_Keyboard.chroma"));
    PluginUseIdleAnimation(USC_IDLE_KEYBOARD, true);
}
```

Use the combined `USC_IDLE_*` selectors with `PluginUseIdleAnimation`. Both keyboard selectors control the same slot. `PluginUseIdleAnimations(true)` enables all registered classes. Pass `false` to disable playback while retaining the selection.

- The idle clip loops whenever its class has no foreground animation. Pausing preserves the foreground frame. Stopping a foreground animation or reaching its end restarts the idle clip at frame 0.
- Idle playback has its own playhead. It does not change foreground playback queries, counts or indexes. `PluginStopAnimationType` leaves it enabled.
- A successful direct paint, preview or `SetEffect` disables idle playback for the affected class. A model-specific paint also disables its class’s idle clip. `PluginStopAll` and Desktop paints disable it for every class. Resetting, unloading or closing the selected clip removes its idle binding. A failed idle frame disables playback on that class until you enable it again.

### Creating and controlling animations

1. Call `PluginCreateAnimationInMemory(type, device)` to get an integer ID with one blank 0.1-second frame. `PluginGetAnimationCount` and `PluginGetAnimationId` enumerate current IDs in creation order. `PluginGetDeviceType` and `PluginGetDevice` report the selectors.
2. Replace frame 0 with `PluginUpdateFrame`, then use `PluginAddFrame` to append frames. A frame contains its duration in seconds, a full color array and optional keyboard overrides. Both lengths count elements. To omit overrides, use a null pointer and 0. Keyboard overrides always use 132 entries, including for extended keyboards. `PluginGetFrame` copies into caller-supplied buffers. Use `PluginGetFrameCount`, `PluginGetFrameDuration` and `PluginGetTotalDuration` for timing information.
3. `PluginPlayAnimation` plays once from the start. `PluginPlayAnimationLoop` takes a loop flag. `PluginPlayAnimationFrame` also chooses the starting frame. All indexes start at 0. The first frame is sent synchronously. The session worker schedules subsequent frames. `PluginLoadAnimation` can prepare frames in advance. `PluginUnloadAnimation` stops playback and releases the encoded frames while keeping the editable data.
4. Use `PluginIsPlaying`, `PluginIsPlayingType`, `PluginHasAnimationLoop` and `PluginIsAnimationPaused` to query playback. `PluginPauseAnimation` preserves the time remaining. `PluginResumeAnimation` takes a loop flag. `PluginGetCurrentFrame` and `PluginSetCurrentFrame` read and change the playhead. Seeking during playback displays the frame immediately.
5. `PluginStopAnimation`, `PluginStopAnimationType` and `PluginStopAll` leave the current colors visible unless an idle clip takes over. `PluginResetAnimation` restores a single blank frame. `PluginCloseAnimation` and `PluginCloseAll` release the data and invalidate the IDs. Closing the session also frees every animation.

Animation operations returning an integer ID use −1 for failure. Integer queries also use −1 for failure, duration queries use zero and boolean queries use false. Void operations ignore invalid requests. Editing copies all input before returning. Acceptable frame durations are finite, positive and at most 3,600 seconds. Playback is limited to 30 automatic updates per second per class. Durations report the requested values. Slow requests delay later frames.

A session holds up to 64 animations and 2,048 frames in total, with at most 1,024 frames in any animation. One animation can play per device class. Both keyboard layouts share the same class for playback, `PluginIsPlayingType` and `PluginStopAnimationType`.

| Successful operation in this session | Effect on local playback |
| --- | --- |
| Start a foreground animation | Replaces the previous animation on that class. If idle was enabled, it restarts when foreground playback ends. |
| Select a stored effect with `SetEffect` or send an immediate paint | Stops any playing or paused animation and disables idle on the targeted class. A Desktop effect takes all registered classes. |
| Apply a physical model effect, stored or direct | Stops playback for that model’s class. The latest shared frame stays on the other models. A later class paint replaces all earlier model colors in that class. |
| Store an effect without applying it, delete it or make a rejected request | Leaves playback unchanged. |

The native kit requests `"unsynapsed_routing":1` at registration. A successful REST PUT returns `published_mask` with the same six bits used at registration. This identifies the logical targets even with no hardware attached. Acknowledgement does not confirm that the user granted access or a physical light displayed anything. Older hosts omit this field. When targeting those hosts, stop playback explicitly before applying stored or physical model effects. Named events are layered separately at the host. Stop competing local playback if those events must remain visible.

`PluginSetDevice(id, type, device)` keeps the ID and name. Changing the target stops the clip, clears its idle binding and replaces its content with one blank frame. Requesting the current target leaves the clip alone.

By default, starting playback or assigning an idle animation prepares the whole clip. `PluginUsePreloading(id, false)` or `PluginUsePreloadingName(name, false)` switches to preparing frames on demand. It preserves cached frames. Explicit `PluginLoadAnimation` and `PluginUnloadAnimation` still prepare or discard the cache.

### Copying and editing clips in memory

Use a temporary copy to customize a preset without changing the original. The following example accepts an open keyboard animation and returns the new ID or −1. Call `PluginPlayAnimation` separately when you want to show it.

```c
int highlight_jump(int source) {
    if (PluginGetDeviceType(source) != USC_2D) return -1;
    int layout = PluginGetDevice(source);
    if (layout != USC_2D_KEYBOARD && layout != USC_2D_KEYBOARD_EXTENDED) return -1;
    int id = PluginCopyAnimation(source, USC_TEXT("Jump hint"));
    if (id < 0) return -1;
    PluginSetKeyColorAllFrames(id, 0x0507, PluginGetRGB(40, 220, 130));
    return id;
}
```

- `PluginCopyAnimation(source, name)` copies the device layout, durations, colors and key overrides into a stopped animation at frame 0. The source can be playing. The copy has its own editable data and no idle binding. `PluginCopyAnimationName(sourceName, name)` takes two labels and returns no status.
- A successful copy closes any existing target with that exact name and assigns a fresh ID. On failure, the previous target stays intact. Copying onto the source itself is invalid. Names are case-sensitive, including on Windows. Use a unique label to avoid replacing another clip.
- These copy operations resolve names only among open animations. They never open or save a file, even when the label ends in `.chroma`. It validates the UTF-16 names and the session's clip and frame limits before replacing a target. An equal-size replacement can fit even at the limit.
- Each operation runs on the same worker as playback. Separate calls from different threads may interleave. Keep the returned ID for a series of edits to one specific copy. Closing or replacing it invalidates that ID.

### Building a frame sequence

These operations also have `Name` variants. Replace each animation ID with its open name, as in `PluginAppendAllFramesName(sourceName, targetName)`. Frame numbers are zero-based.

| Call | Result |
| --- | --- |
| `PluginMakeBlankFrames(id, count, seconds, color)` | Replaces the sequence with 1–1,024 frames of one color and duration. Clears key overrides. |
| `PluginInsertFrame(id, sourceFrame, targetFrame)` | Duplicates the source frame before the target. Use the current frame count as the target to append. |
| `PluginTrimFrame(id, frame)` | Removes the specified frame. At least one frame must remain. |
| `PluginAppendAllFrames(source, target)` | Adds the source sequence to the end of a target with the same device and layout. Appending a clip to itself doubles it once. |
| `PluginFillColor(id, frame, color)` | Fills one frame's visual grid or strip, preserving keyboard overrides. |
| `PluginFillColorAllFrames(id, color)` | Applies the same fill to every frame. |

Creating blank frames, inserting and trimming keep the ID, stop the affected animation, remove its idle binding and reset its playhead to 0. Appending preserves the playhead. Each operation checks limits before committing any change. A failed operation leaves the old sequence and playback intact. Color and frame edits become visible on the next display of that frame. Editing alone sends no lighting request.

### Timing, colors and layers

Sequence changes keep the ID, stop playback and reset the playhead. `PluginInsertDelay` inserts a count of duplicate frames after an index. `PluginDuplicateFirstFrame` replaces the sequence with copies of frame 0. `PluginDuplicateFrames` doubles each frame in place. `PluginDuplicateMirrorFrames` appends a reversed copy including both endpoints. `PluginReduceFrames` drops every nth frame counting from one. Trimming the start removes a count, while trimming the end keeps the indicated last frame.

Fades interpolate by frame index. The supplied index stays at full brightness. A start fade begins at black, and an end fade finishes at black. Horizontal mirrors reverse each row or strip. Vertical mirrors swap rows. Logical key overrides stay on their original keys.

The [header](UnSynapsedChroma.h) lists the packed color, RGB, gradient, threshold and channel operations. Color transforms update the background and enabled key colors. Thresholds compare each component inclusively. `PluginSetChromaCustomFlag(id, false)` bakes overrides into the current grid and clears the key plane. Enabling the flag snapshots the current effective key colors.

For layered editing, the two clips must use the same canvas. Whole-animation copies use the target timeline and repeat shorter source sequences. An explicit frame offset places source frames on the target and clips at either edge. Overlapping self-copies read the original data. `PluginCopyAllKeys` transfers both planes. Masked operations use the original target color and preserve explicit target key overrides when the source has only background there. Selecting individual keys writes explicit overrides, even for black. Painting or layering a playing clip updates its next display without restarting the animation.

### Frame editing and previews

- `PluginGet1DColor` and `PluginSet1DColor` address an LED by index. `PluginGet2DColor` and `PluginSet2DColor` address a row and column on the visual grid. The indexes start at 0 and use the dimensions in the selector table. These calls leave keyboard overrides untouched.
- `PluginSetKeyColor` and `PluginSetKeysColor` override one key or a list of 1–132 keys on a frame. `PluginSetKeyColorAllFrames` and `PluginSetKeysColorAllFrames` apply to every frame. A key uses an RZKEY value, with the 6 × 22 row in the high byte and column in the low byte. For example, W is `0x0203`. Pass `0x00BBGGRR` or [set bit 24 yourself](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/Cpp_UnitTests/UnitTest.cpp#L839-L845) with `0x01BBGGRR`. Both forms enable the override, even for black. Invalid colors or key lists leave all frames unchanged.
- `PluginGetKeyColor` returns the effective 24-bit color. An enabled override takes precedence. Otherwise this client samples the corresponding background cell, adding one row and one column for the border on extended keyboards. To examine or remove overrides, read the planes with `PluginGetFrame`, zero the desired key entries and write both planes with `PluginUpdateFrame`.
- The pixel and key accessors above and `PluginUpdateFrame` also have `Name` variants, such as `PluginSetKeysColorAllFramesName` and `PluginUpdateFrameName`. Use ordinary 24-bit colors for visual planes and pixel setters. In a raw key plane, write `0x01000000 | color` to enable an override. Only raw key planes also accept the legacy `0xFF` high byte.
- `PluginOverrideFrameDuration` sets the duration on every frame. It restarts the current frame's time budget during playback or on resume. `PluginGetPlayingAnimationCount` and `PluginGetPlayingAnimationId` enumerate playing animations in creation order and exclude paused animations.
- Color edits become visible the next time a frame is sent. `PluginPreviewFrame` displays one frame immediately and moves the playhead to that frame. A successful preview stops any playing or paused animation on that device class.

### Scripting and compatibility

Use the exact declarations in [UnSynapsedChroma.h](UnSynapsedChroma.h). The `D` variants accept numbers from scripting engines. Pass 0 or 1 for a boolean and whole numbers for integer arguments. Conversions that would truncate an index or overflow return −1. For a typed void function, a result of 0 indicates dispatch only. Check the result with a getter when the host needs confirmation.

- `PluginGetKeyColorD` takes a name. `PluginSet2DColorNameD` takes one [row-major position](https://github.com/razerofficial/GameMakerChromaExtension/blob/master/README.md) equal to `row * columns + column`.
- `PluginSubtractThresholdColorsMinMaxRGBNameD` retains its integer arguments.
- The native kit provides 536 of the 552 methods checked by the linked Unicode loader, 18 core functions and the size-checked byte loader. This is interface coverage. A game may still require its vendor runtime. The kit omits the 13 cloud streaming methods, two vendor library unload methods and the unsized memory reader.

## Local transport and privacy

The client checks for the UnSynapsed provider at `http://127.0.0.1:54235/razer/chromasdk`, verifies that the returned session ID and loopback URI match, and talks only to IPv4 loopback. It uses no proxy, authentication, cookies or redirects. The provider name is a compatibility check. Another local program could impersonate the server.

Only send public titles and lighting event names. Registration omits author, contact and description fields. A worker sends a heartbeat approximately every two seconds. On Windows, it can also report whether its own process has foreground focus. It sends no window title or process ID. Linux and macOS omit that hint. When a process exits without cleanup, the host expires inactive sessions after 15 seconds.

## Interface references

This independent implementation uses the documented [core calls](https://assets.razerzone.com/dev_portal/C%2B%2B/en/_rz_chroma_s_d_k_8h_source.html), [effect layouts](https://assets.razerzone.com/dev_portal/C%2B%2B/en/_rz_chroma_s_d_k_types_8h_source.html), [status codes](https://assets.razerzone.com/dev_portal/C%2B%2B/en/_razer_s_d_k_2_rz_errors_8h.html) and [Desktop REST format](https://assets.razerzone.com/dev_portal/REST/html/md__r_e_s_t_external_03_desktop.html). The archived [low-level declarations](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/CChromaEditorLibrary/RzChromaSDK.h) and [device selectors](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/CChromaEditorLibrary/RzChromaSDKTypes.h) specify the status and event interfaces.

The runtime entry points follow the public [Chroma C++ documentation](https://doc.wyvrn.com/docs/chroma-sdk/chroma-cpp-sdk/), [Unicode function declarations](https://github.com/WyvrnOfficial/CSDK_ChromaSDK_GameSample/blob/b8b93e912793a7ae39c0376c401cf3936689fff4/Razer/UnicodeChromaAnimationAPI.h) and [plug-in device selectors](https://github.com/WyvrnOfficial/CSDK_ChromaSDK_GameSample/blob/b8b93e912793a7ae39c0376c401cf3936689fff4/Razer/ChromaSDKPluginTypes.h). See the [WYVRN event guide](https://doc.wyvrn.com/docs/wyvrn-sdk/cpp/) and [registration layout](https://github.com/WyvrnOfficial/CSDK_WyvrnSDK_GameSample/blob/795dd99c2bd216795e04ca201d7b3d8a9ee5ac87/Razer/WyvrnSDKTypes.h) for named lighting events.

The C header represents output references as pointers. The HTTP status, model lookup, focus and event messages are UnSynapsed extensions. Model lookups send a GET to the session’s `/chromasdk/devid=GUID` path and read the [device information](https://assets.razerzone.com/dev_portal/docs/_rz_chroma_s_d_k_8h.html) from the host. No vendor source, headers or binaries are distributed.
