// Link against the matching UnSynapsedChroma library.
// Run without arguments to check status without sending colors.
#include "UnSynapsedChroma.h"
#include <chrono>
#include <cstdio>
#include <exception>
#include <filesystem>
#include <thread>

static USC_Result animation() {
    const int id = PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD);
    if (id < 0) return USC_FAILURE;
    int colors[6 * 22]{};
    const int w = 0x0203; // RZKEY_W
    bool ok = PluginAddFrame(id, 0.75f, colors, 132) == id;
    if (ok) ok = PluginOverrideFrameDuration(id, 0.75f) == id;
    if (ok) {
        PluginSetKeyColor(id, 0, w, PluginGetRGB(32, 185, 134));
        PluginSetKeyColor(id, 1, w, PluginGetRGB(60, 145, 220));
        PluginPlayAnimationLoop(id, true);
        std::this_thread::sleep_for(std::chrono::seconds(3));
        ok = PluginIsPlaying(id);
        if (PluginStopAnimation(id) != id) ok = false;
    }
    if (PluginCloseAnimation(id) != id) ok = false;
    return ok ? USC_SUCCESS : USC_FAILURE;
}

// A title that sends only named events needs just these three entry points.
static USC_Result hotkeys(const USC_AppInfo* app) {
    USC_Result result = PluginCoreInitSDK(app);
    if (result) return result;
    result = PluginCoreSetEventName(USC_TEXT("@Idle_Green;hotkeys=W,A,S,D"));
    if (!result) {
        std::this_thread::sleep_for(std::chrono::seconds(3));
        result = PluginCoreSetEventName(USC_TEXT("@ClearHotkeys"));
    }
    const USC_Result closed = PluginCoreUnInit();
    return result ? result : closed;
}

static USC_Result play_file(const USC_Char* path) {
    const int id = PluginOpenAnimation(path);
    if (id < 0) {
        std::fprintf(stderr, "Cannot open this local version 1 .chroma file. Check its path, format and length.\n");
        return USC_INVALID_DATA;
    }
    PluginPlayAnimationLoop(id, true);
    if (PluginIsPlaying(id)) std::this_thread::sleep_for(std::chrono::seconds(3));
    const bool playing = PluginIsPlaying(id);
    const bool stopped = PluginStopAnimation(id) == id;
    const bool closed = PluginCloseAnimation(id) == id;
    return playing && stopped && closed ? USC_SUCCESS : USC_FAILURE;
}

#ifdef _WIN32
int wmain(int argc, wchar_t** argv) {
#else
int main(int argc, char** argv) {
#endif
    const auto option = argc > 1 ? std::filesystem::path(argv[1]) : std::filesystem::path{};
    const bool demo = argc == 2 && option == "--demo";
    const bool animate = argc == 2 && option == "--animate";
    const bool events = argc == 2 && option == "--hotkeys";
    const bool play = argc == 3 && option == "--play";
    if (argc != 1 && !demo && !animate && !events && !play) {
        std::fprintf(stderr, "Usage: chroma-sample [--demo | --hotkeys | --animate | --play path.chroma]\n");
        return 2;
    }

    USC_AppInfo app{USC_TEXT("Native lighting example"), {}, {}, USC_SUPPORT_KEYBOARD, USC_APPLICATION};
    if (play) app.supported = USC_SUPPORT_ALL;
    if (events) {
        const auto result = hotkeys(&app);
        if (result) std::fprintf(stderr, "Hotkey example failed (%d).\n", static_cast<int>(result));
        return result ? 1 : 0;
    }
    USC_Result result = InitSDK(&app);
    if (result) {
        std::fprintf(stderr, "InitSDK failed (%d). Check UnSynapsed game lighting.\n", static_cast<int>(result));
        return 1;
    }

    USC_Bool active = 0;
    USC_DeviceInfo device{USC_DEVICE_KEYBOARD, 0};
    if (play) device.type = USC_DEVICE_ALL;
    result = IsActive(&active);
    if (!result) result = IsConnected(&device);
    if (!result) std::printf("Active = %d, %s available = %u\n", active,
                             play ? "device" : "keyboard", device.connected);

    if (!result && play) {
#ifdef _WIN32
        result = play_file(argv[2]);
#else
        try {
            result = play_file(std::filesystem::path(argv[2]).u16string().c_str());
        } catch (const std::exception&) {
            result = USC_INVALID_PARAMETER;
        }
#endif
    }
    if (!result && animate) result = animation();
    if (!result && demo) {
        USC_KeyboardKeys frame{};
        frame.key[2][3] = 0x01000000u | 0x008cd240u;
        USC_Guid id{};
        result = CreateKeyboardEffect(USC_KEYBOARD_CUSTOM_KEY, &frame, &id);
        if (!result) {
            result = SetEffect(id);
            if (!result) std::this_thread::sleep_for(std::chrono::seconds(3));
            const USC_Result removed = DeleteEffect(id);
            if (!result) result = removed;
        }
    }

    const USC_Result closed = UnInit();
    if (!result) result = closed;
    if (result) std::fprintf(stderr, "Lighting request failed (%d).\n", static_cast<int>(result));
    return result ? 1 : 0;
}
