// Device order and filename convention from the public Chroma C++ SDK.
// https://doc.wyvrn.com/docs/chroma-sdk/chroma-cpp-sdk/#play-chroma-animation
// https://github.com/WyvrnOfficial/CSDK_ChromaSDK_GameSample/blob/b8b93e912793a7ae39c0376c401cf3936689fff4/Razer/ChromaSDKPluginTypes.h#L46-L56
#include "client.h"
#include <iterator>

namespace chroma {
namespace {
struct Device {
    uint32_t mask;
    Text suffix;
};

// The documented composite set has six filenames. The keyboard file
// can hold either keyboard layout. Do not probe for arbitrary extensions.
constexpr Device devices[] = {
    {USC_SUPPORT_LINK,     USC_TEXT("_ChromaLink.chroma")},
    {USC_SUPPORT_HEADSET,  USC_TEXT("_Headset.chroma")},
    {USC_SUPPORT_KEYBOARD, USC_TEXT("_Keyboard.chroma")},
    {USC_SUPPORT_KEYPAD,   USC_TEXT("_Keypad.chroma")},
    {USC_SUPPORT_MOUSE,    USC_TEXT("_Mouse.chroma")},
    {USC_SUPPORT_MOUSEPAD, USC_TEXT("_Mousepad.chroma")}
};
static_assert(std::size(devices) == USC_IDLE_KEYBOARD_EXTENDED);
} // namespace

void Composite::select(const Session& session, Text base) {
    const auto stem = base.substr(base.find_last_of(USC_TEXT("/\\")) + 1);
    if (stem.empty() || stem == USC_TEXT(".") || stem == USC_TEXT(".."))
        throw Error{USC_INVALID_PARAMETER};
    for (const auto& device : devices) {
        if (!(session.supported & device.mask)) continue;
        if (base.size() + device.suffix.size() >= name_capacity) throw Error{USC_INVALID_PARAMETER};
        std::basic_string<USC_Char> path(base);
        path.append(device.suffix);
        const int id = session.player.find(path);
        members.push_back({device.mask, std::move(path), id, {}});
    }
}

void Composite::read() {
    for (auto& member : members) {
        if (member.id >= 0) continue;
        try {
            member.bytes = read_animation_file(member.name);
        } catch (const Error& error) {
            // A partial set is valid. A present but unreadable member
            // must not let its siblings start a different animation.
            if (error.code != USC_NOT_FOUND) throw;
        }
    }
}

void Composite::apply(Session& session, Action action, bool loop) {
    auto& player = session.player;
    if (action == Action::Load || action == Action::Play) {
        // The gate holds the same session across both submissions.
        // Validate the whole set against shared quotas before painting.
        try {
            for (auto& member : members) {
                if (!member.bytes.empty()) member.id = player.open(session, member.name, member.bytes);
                if (member.id < 0) continue;
                auto& clip = player.get(member.id);
                if (clip.target.mask != member.mask) throw Error{USC_INVALID_DATA};
                if (action == Action::Load || clip.preloading) clip.load();
                else clip.frames.front().prepare(clip.target);
            }
        } catch (...) {
            for (const auto& member : members)
                if (!member.bytes.empty() && member.id >= 0) player.clips.erase(member.id);
            throw;
        }
        if (action == Action::Load) return;
    }

    for (const auto& member : members) {
        if (member.id < 0) continue;
        auto& clip = player.get(member.id);
        if (clip.target.mask != member.mask) continue;
        if (action == Action::Play) {
            try {
                player.play(session, clip, 0, loop);
            } catch (...) {
                // The host accepts individual class frames. A later
                // failure cannot retract a previous frame. Stop only
                // these newly started loops and never replay a request.
                for (const auto& started : members) {
                    if (&started == &member) break;
                    if (started.id >= 0) player.get(started.id).stop();
                }
                throw;
            }
        } else if (action == Action::Stop) {
            clip.stop();
        } else if (action == Action::Unload) {
            clip.unload();
        } else {
            player.clips.erase(member.id);
        }
    }
}

} // namespace chroma

void USC_CALL PluginSetIdleAnimation(int id) {
    chroma::invoke([=](chroma::Session& s) { s.player.set_idle(s.player.get(id)); });
}

void USC_CALL PluginSetIdleAnimationName(const USC_Char* path) {
    const int id = PluginOpenAnimation(path);
    if (id >= 0) PluginSetIdleAnimation(id);
}

void USC_CALL PluginUseIdleAnimation(int device, bool flag) {
    if (device == USC_IDLE_KEYBOARD_EXTENDED) device = USC_IDLE_KEYBOARD;
    if (device < 0 || static_cast<size_t>(device) >= std::size(chroma::devices)) return;
    const auto mask = chroma::devices[static_cast<size_t>(device)].mask;
    chroma::invoke([=](chroma::Session& s) { s.player.use_idle(mask & s.supported, flag); });
}

void USC_CALL PluginUseIdleAnimations(bool flag) {
    chroma::invoke([=](chroma::Session& s) { s.player.use_idle(s.supported, flag); });
}
