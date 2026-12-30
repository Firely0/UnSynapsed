// Optional C++20 bindings for cooperative applications. The caller keeps
// its trusted module loaded through the last call, including UnInit.
// Resolving a profile never starts a session or sends lighting commands.
#pragma once

#include "UnSynapsedChroma.h"
#include <array>
#include <bit>
#include <initializer_list>
#include <string>
#include <string_view>
#include <type_traits>
#include <vector>

namespace unsynapsed::chroma {

enum class Profile {
    status, classes, model, events, notifications,
    plugin_classes, plugin_events, files, bytes, frames, labels, numeric
};

enum class Availability { ready, missing, unsupported_platform };

struct Capability {
    Profile profile;
    const char* name;
    Availability state;
    const char* missing;

    explicit operator bool() const noexcept { return state == Availability::ready; }
};

struct Bindings {
    // Each pointer has exactly the C declaration, including calling convention.
    // Clients needing additional calls can resolve them using the same header.
#define USC_SUBSET(X) \
    X(InitSDK) X(UnInit) X(IsActive) X(IsConnected) X(QueryDevice) X(SetEventName) \
    X(CreateEffect) X(CreateKeyboardEffect) X(CreateMouseEffect) X(CreateHeadsetEffect) \
    X(CreateMousepadEffect) X(CreateKeypadEffect) X(CreateChromaLinkEffect) X(SetEffect) X(DeleteEffect) \
    X(RegisterEventNotification) X(UnregisterEventNotification) \
    X(PluginCoreInitSDK) X(PluginCoreUnInit) X(PluginCoreSetEventName) \
    X(PluginCoreCreateKeyboardEffect) X(PluginCoreCreateMouseEffect) X(PluginCoreCreateHeadsetEffect) \
    X(PluginCoreCreateMousepadEffect) X(PluginCoreCreateKeypadEffect) X(PluginCoreCreateChromaLinkEffect) \
    X(PluginCoreSetEffect) X(PluginCoreDeleteEffect) X(PluginInitSDK) X(PluginUninit) \
    X(PluginOpenAnimation) X(USC_OpenAnimationBytes) X(PluginPlayAnimationLoop) X(PluginIsPlaying) \
    X(PluginStopAnimation) X(PluginCloseAnimation) X(PluginGetFrameCount) X(PluginCreateAnimationInMemory) \
    X(PluginAddFrame) X(PluginOverrideFrameDuration) X(PluginSetKeyColor) X(PluginGetRGB) \
    X(PluginGetLibraryLoadedState) X(PluginUseForwardChromaEvents) X(PluginPlayAnimationName) X(PluginStopAnimationName) \
    X(PluginInitD) X(PluginUninitD) X(PluginIsInitializedD) X(PluginPlayAnimationNameD) \
    X(PluginStopAnimationNameD) X(PluginCloseAnimationNameD)

#define USC_POINTER(symbol) decltype(&::symbol) symbol = nullptr;
    USC_SUBSET(USC_POINTER)
#undef USC_POINTER

    // resolve must return a pointer (GetProcAddress or dlsym) or null.
    // A missing entry affects only the profiles that require it.
    template<class Resolve>
    static Bindings load(Resolve&& resolve) {
        Bindings out;
#define USC_LOOKUP(symbol) out.symbol = convert<decltype(out.symbol)>(resolve(#symbol));
        USC_SUBSET(USC_LOOKUP)
#undef USC_LOOKUP
#undef USC_SUBSET
        return out;
    }

    static constexpr std::array profiles{
        Profile::status, Profile::classes, Profile::model, Profile::events, Profile::notifications,
        Profile::plugin_classes, Profile::plugin_events, Profile::files, Profile::bytes,
        Profile::frames, Profile::labels, Profile::numeric
    };

    // Reports symbol availability for one concrete workflow. Initialization,
    // host permissions, model support and individual results are separate.
    Capability check(Profile p) const noexcept {
        const auto need = [p](const char* name, std::initializer_list<Requirement> required) {
            for (const auto& entry : required) {
                if (!entry.present) return Capability{p, name, Availability::missing, entry.name};
            }
            return Capability{p, name, Availability::ready, nullptr};
        };
#define USC_NEED(symbol) Requirement{#symbol, symbol != nullptr}
#define USC_DIRECT USC_NEED(InitSDK), USC_NEED(UnInit)
#define USC_PLUGIN USC_NEED(PluginCoreInitSDK), USC_NEED(PluginCoreUnInit)
#define USC_PLAYBACK USC_NEED(PluginInitSDK), USC_NEED(PluginUninit), USC_NEED(PluginPlayAnimationLoop), \
    USC_NEED(PluginIsPlaying), USC_NEED(PluginStopAnimation), USC_NEED(PluginCloseAnimation)
        switch (p) {
            case Profile::status:
                return need("status", {USC_DIRECT, USC_NEED(IsActive), USC_NEED(IsConnected)});
            case Profile::classes:
                return need("classes", {USC_DIRECT, USC_NEED(CreateKeyboardEffect), USC_NEED(CreateMouseEffect),
                    USC_NEED(CreateHeadsetEffect), USC_NEED(CreateMousepadEffect), USC_NEED(CreateKeypadEffect),
                    USC_NEED(CreateChromaLinkEffect), USC_NEED(SetEffect), USC_NEED(DeleteEffect)});
            case Profile::model:
                return need("model", {USC_DIRECT, USC_NEED(QueryDevice), USC_NEED(CreateEffect),
                    USC_NEED(SetEffect), USC_NEED(DeleteEffect)});
            case Profile::events:
                return need("events", {USC_DIRECT, USC_NEED(SetEventName)});
            case Profile::notifications:
#ifdef _WIN32
                return need("notifications", {USC_DIRECT, USC_NEED(RegisterEventNotification),
                    USC_NEED(UnregisterEventNotification)});
#else
                return {p, "notifications", Availability::unsupported_platform, nullptr};
#endif
            case Profile::plugin_classes:
                return need("plugin-classes", {USC_PLUGIN, USC_NEED(PluginCoreCreateKeyboardEffect),
                    USC_NEED(PluginCoreCreateMouseEffect), USC_NEED(PluginCoreCreateHeadsetEffect),
                    USC_NEED(PluginCoreCreateMousepadEffect), USC_NEED(PluginCoreCreateKeypadEffect),
                    USC_NEED(PluginCoreCreateChromaLinkEffect), USC_NEED(PluginCoreSetEffect), USC_NEED(PluginCoreDeleteEffect)});
            case Profile::plugin_events:
                return need("plugin-events", {USC_PLUGIN, USC_NEED(PluginCoreSetEventName)});
            case Profile::files:
                return need("files", {USC_PLAYBACK, USC_NEED(PluginOpenAnimation)});
            case Profile::bytes:
                return need("bytes", {USC_PLAYBACK, USC_NEED(USC_OpenAnimationBytes), USC_NEED(PluginGetFrameCount)});
            case Profile::frames:
                return need("frames", {USC_PLAYBACK, USC_NEED(PluginCreateAnimationInMemory), USC_NEED(PluginAddFrame),
                    USC_NEED(PluginOverrideFrameDuration), USC_NEED(PluginSetKeyColor), USC_NEED(PluginGetRGB)});
            case Profile::labels:
                return need("labels", {USC_PLUGIN, USC_NEED(PluginCoreSetEventName),
                    USC_NEED(PluginGetLibraryLoadedState), USC_NEED(PluginUseForwardChromaEvents), USC_NEED(PluginOpenAnimation),
                    USC_NEED(PluginPlayAnimationLoop), USC_NEED(PluginStopAnimationName)});
            case Profile::numeric:
                return need("numeric", {USC_NEED(PluginInitD), USC_NEED(PluginUninitD), USC_NEED(PluginIsInitializedD),
                    USC_NEED(PluginPlayAnimationNameD), USC_NEED(PluginStopAnimationNameD), USC_NEED(PluginCloseAnimationNameD)});
        }
#undef USC_PLAYBACK
#undef USC_PLUGIN
#undef USC_DIRECT
#undef USC_NEED
        return {p, "unknown", Availability::missing, "unknown profile"};
    }

private:
    struct Requirement { const char* name; bool present; };

    template<class T, class Ptr>
    static T convert(Ptr value) noexcept {
        static_assert(std::is_pointer_v<Ptr> && sizeof(T) == sizeof(Ptr));
        return value ? std::bit_cast<T>(value) : nullptr;
    }
};

// Explicit startup adapter for a client using both local clips and public
// event labels. Own one session on the application's lighting thread.
// Leave global label forwarding off. Only exact opt-ins get an event call.
class LabelSession {
    using Text = std::basic_string<USC_Char>;
    using View = std::basic_string_view<USC_Char>;
    Bindings client;
    std::vector<Text> approved;
    bool active = false;

    // Mirror the host's Unicode trim rule without changing the caller's
    // locale. The remaining whitespace controls are rejected below.
    static bool edge_space(USC_Char c) noexcept {
        return c == ' ' || c == 0xa0 || c == 0x1680 || (c >= 0x2000 && c <= 0x200a)
            || c == 0x2028 || c == 0x2029 || c == 0x202f || c == 0x205f || c == 0x3000;
    }

    static bool public_name(View name) noexcept {
        if (name.empty() || name.size() > 256 || edge_space(name.front()) || edge_space(name.back())
            || name.find_first_of(USC_TEXT("./\\:;=")) != View::npos)
            return false;
        size_t count = 0;
        for (size_t i = 0; i < name.size(); ++i) {
            const auto c = name[i];
            if (c < 32 || (c >= 0x7f && c <= 0x9f) || (c >= 0x202a && c <= 0x202e)
                || (c >= 0x2066 && c <= 0x2069) || ++count > 128) return false;
            if (c >= 0xd800 && c <= 0xdfff) {
                if (c >= 0xdc00 || ++i == name.size() || name[i] < 0xdc00 || name[i] > 0xdfff)
                    return false;
            }
        }
        return true;
    }

public:
    explicit LabelSession(const Bindings& api) : client(api) {}
    LabelSession(const LabelSession&) = delete;
    LabelSession& operator=(const LabelSession&) = delete;
    ~LabelSession() { if (active) close(); }

    USC_Result start(bool enabled, const USC_AppInfo& app, std::initializer_list<View> labels = {}) {
        if (active) return USC_ALREADY_INITIALIZED;
        if (!enabled) return USC_SERVICE_NOT_ACTIVE;
        if (!client.check(Profile::labels)) return USC_NOT_SUPPORTED;
        if (labels.size() > 256) return USC_INVALID_PARAMETER;
        std::vector<Text> reviewed;
        for (const auto label : labels) {
            if (!public_name(label)) return USC_INVALID_PARAMETER;
            reviewed.emplace_back(label);
        }
        const auto status = client.PluginCoreInitSDK(&app);
        if (status != USC_SUCCESS) return status;
        active = true;
        approved.swap(reviewed);
        client.PluginUseForwardChromaEvents(false);
        return USC_SUCCESS;
    }

    struct Dispatch {
        USC_Result status;
        bool event_requested;
        int clip;
    };

    // The return value distinguishes a dispatched event, a local clip ID
    // and an unrecognized name. Playback sends only indexed frame data.
    Dispatch play(View name, bool loop) const {
        if (!active) return {USC_NOT_VALID_STATE, false, -1};
        if (name.empty() || name.size() > 1023 || name.find(USC_Char{}) != View::npos)
            return {USC_INVALID_PARAMETER, false, -1};
        const auto status = client.PluginGetLibraryLoadedState();
        if (status != USC_SUCCESS) return {status, false, -1};
        Text label(name);
        Dispatch dispatch{USC_SUCCESS, false, -1};
        for (const auto& entry : approved) {
            if (name == entry) {
                dispatch = {client.PluginCoreSetEventName(label.c_str()), true, -1};
                break;
            }
        }
        // An unrelated call enabling global forwarding cannot expose the
        // private name through indexed playback.
        dispatch.clip = client.PluginOpenAnimation(label.c_str());
        if (dispatch.clip >= 0) client.PluginPlayAnimationLoop(dispatch.clip, loop);
        if (dispatch.status == USC_SUCCESS) dispatch.status = client.PluginGetLibraryLoadedState();
        if (!dispatch.event_requested && dispatch.clip < 0 && dispatch.status == USC_SUCCESS)
            dispatch.status = USC_NOT_FOUND;
        return dispatch;
    }

    USC_Result close() {
        if (!active) return USC_NOT_VALID_STATE;
        approved.clear();
        active = false;
        return client.PluginCoreUnInit();
    }
};
} // namespace unsynapsed::chroma
