// Opt-in Unicode runtime entry points. All facades share the same session.
#include "client.h"
#include <cstring>

namespace {
using namespace chroma;

USC_Result custom(int type, int device, const int* colors, const int* keys = nullptr) {
    return invoke([=](Session& session) {
        const auto& target = registered(session, type, device);
        session.publish(target.encode_pixels(colors, keys));
        session.player.take_over(target.mask);
    });
}

void fill(int type, int device, const int* color) {
    invoke([=](Session& session) {
        const auto& target = registered(session, type, device);
        session.draw(target.mask, color ? target.solid : USC_NONE, color, nullptr);
    });
}
} // namespace

USC_Result USC_CALL PluginCoreInit() {
    return Init();
}

USC_Result USC_CALL PluginCoreInitSDK(const USC_AppInfo* app) {
    return InitSDK(app);
}

USC_Result USC_CALL PluginCoreUnInit() {
    return UnInit();
}

USC_Result USC_CALL PluginCoreIsActive(USC_Bool* active) {
    return IsActive(active);
}

USC_Result USC_CALL PluginCoreIsConnected(USC_DeviceInfo* info) {
    return IsConnected(info);
}

USC_Result USC_CALL PluginCoreSetEventName(const USC_Char* name) {
    return SetEventName(name);
}

USC_Result USC_CALL PluginCoreQueryDevice(USC_Guid device, USC_DeviceInfo* info) {
    return QueryDevice(device, info);
}

USC_Result USC_CALL PluginCoreCreateEffect(USC_Guid device, int effect, const void* data, USC_Guid* id) {
    return CreateEffect(device, effect, data, id);
}

USC_Result USC_CALL PluginCoreCreateKeyboardEffect(int effect, const void* data, USC_Guid* id) {
    return CreateKeyboardEffect(effect, data, id);
}

USC_Result USC_CALL PluginCoreCreateMouseEffect(int effect, const void* data, USC_Guid* id) {
    return CreateMouseEffect(effect, data, id);
}

USC_Result USC_CALL PluginCoreCreateHeadsetEffect(int effect, const void* data, USC_Guid* id) {
    return CreateHeadsetEffect(effect, data, id);
}

USC_Result USC_CALL PluginCoreCreateMousepadEffect(int effect, const void* data, USC_Guid* id) {
    return CreateMousepadEffect(effect, data, id);
}

USC_Result USC_CALL PluginCoreCreateKeypadEffect(int effect, const void* data, USC_Guid* id) {
    return CreateKeypadEffect(effect, data, id);
}

USC_Result USC_CALL PluginCoreCreateChromaLinkEffect(int effect, const void* data, USC_Guid* id) {
    return CreateChromaLinkEffect(effect, data, id);
}

USC_Result USC_CALL PluginCoreSetEffect(USC_Guid id) {
    return SetEffect(id);
}

USC_Result USC_CALL PluginCoreDeleteEffect(USC_Guid id) {
    return DeleteEffect(id);
}

USC_Result USC_CALL PluginInit() { return Init(); }
USC_Result USC_CALL PluginInitSDK(const USC_AppInfo* app) { return InitSDK(app); }
USC_Result USC_CALL PluginUninit() { return UnInit() == USC_SUCCESS ? 0 : -1; }

USC_Result USC_CALL PluginGetLibraryLoadedState() {
    // The local core and plugin share one library and session. Query the
    // worker under the API gate, including detection of a lost connection.
    return invoke([](Session&) {});
}

double USC_CALL PluginGetLibraryLoadedStateD() {
    return static_cast<double>(PluginGetLibraryLoadedState());
}

bool USC_CALL PluginIsInitialized() {
    return PluginGetLibraryLoadedState() == USC_SUCCESS;
}

bool USC_CALL PluginIsPlatformSupported() { return true; }

int USC_CALL PluginGetRGB(int red, int green, int blue) {
    if (red < 0 || red > 255 || green < 0 || green > 255 || blue < 0 || blue > 255) return -1;
    return red | (green << 8) | (blue << 16);
}

int USC_CALL PluginGetMaxLeds(int device) {
    const auto target = canvas(USC_1D, device);
    return target ? target->count() : -1;
}

int USC_CALL PluginGetMaxRow(int device) {
    const auto target = canvas(USC_2D, device);
    return target ? target->rows : -1;
}

int USC_CALL PluginGetMaxColumn(int device) {
    const auto target = canvas(USC_2D, device);
    return target ? target->columns : -1;
}

USC_Result USC_CALL PluginSetEffectCustom1D(int device, const int* colors) {
    return custom(USC_1D, device, colors);
}

USC_Result USC_CALL PluginSetEffectCustom2D(int device, const int* colors) {
    return custom(USC_2D, device, colors);
}

USC_Result USC_CALL PluginSetEffectKeyboardCustom2D(int device, const int* colors, const int* keys) {
    if (!keys) return USC_INVALID_PARAMETER;
    return custom(USC_2D, device, colors, keys);
}

USC_Result USC_CALL PluginCreateEffect(USC_Guid device, int effect, const int* colors,
                                       int count, USC_Guid* id) {
    // The plug-in takes a flat color buffer. The core API takes a different
    // layout for physical model GUIDs. Check counts before reading any bytes.
    if (effect == USC_NONE) {
        if (count) return USC_INVALID_PARAMETER;
        return CreateEffect(device, effect, nullptr, id);
    }
    if (!colors) return USC_INVALID_PARAMETER;
    const bool all = std::memcmp(&device, &desktop, sizeof device) == 0;
    if (effect == USC_GENERIC_STATIC) {
        if (count != 1) return USC_INVALID_PARAMETER;
        if (all) return CreateEffect(device, effect, colors, id);
        USC_GenericStatic data{sizeof(USC_GenericStatic), 0, static_cast<uint32_t>(*colors)};
        return CreateEffect(device, effect, &data, id);
    }
    if (effect != USC_GENERIC_CUSTOM) return USC_NOT_SUPPORTED;
    if (count != (all ? 19 * 37 : 30 * 30)) return USC_INVALID_PARAMETER;
    if (all) return CreateEffect(device, effect, colors, id);
    USC_GenericCustom data{sizeof(USC_GenericCustom), 0, {}};
    std::memcpy(data.color, colors, sizeof data.color);
    return CreateEffect(device, effect, &data, id);
}

// C pointers provide the binary layout of the plug-in's ID references.
// The core API instead receives the complete GUID by value.
USC_Result USC_CALL PluginSetEffect(const USC_Guid* id) {
    return id ? SetEffect(*id) : USC_INVALID_PARAMETER;
}

USC_Result USC_CALL PluginDeleteEffect(const USC_Guid* id) {
    return id ? DeleteEffect(*id) : USC_INVALID_PARAMETER;
}

void USC_CALL PluginSetStaticColor(int type, int device, int color) {
    fill(type, device, &color);
}

void USC_CALL PluginSetStaticColorAll(int color) {
    CreateEffect(desktop, USC_GENERIC_STATIC, &color, nullptr);
}

void USC_CALL PluginStaticColor(int type, int device, int color) {
    PluginSetStaticColor(type, device, color);
}

void USC_CALL PluginStaticColorAll(int color) {
    PluginSetStaticColorAll(color);
}

void USC_CALL PluginClearAnimationType(int type, int device) {
    fill(type, device, nullptr);
}

void USC_CALL PluginClearAll() {
    CreateEffect(desktop, USC_NONE, nullptr, nullptr);
}
