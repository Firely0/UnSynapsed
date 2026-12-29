// Named operations use the same monotonic IDs as the indexed APIs. A
// concurrent close between lookup and use can only invalidate that ID.
#include "client.h"
#include <algorithm>

using chroma::Session;
using chroma::Text;
using chroma::animation_name;
using chroma::invoke;
using chroma::max_file_bytes;
using chroma::name_capacity;

int USC_CALL USC_OpenAnimationBytes(const uint8_t* data, size_t byte_count, const USC_Char* name) {
    if (!data || byte_count < 10 || byte_count > max_file_bytes) return -1;
    int id = -1;
    const auto result = invoke([&](Session& session) {
        const auto label = name ? animation_name(name) : Text{};
        id = session.player.open(session, label, {data, byte_count});
    });
    return result == USC_SUCCESS ? id : -1;
}

int USC_CALL PluginGetAnimation(const USC_Char* name) {
    // The explicit getter shares Open's single transaction. An exact
    // open label takes precedence over a file with the same name.
    return PluginOpenAnimation(name);
}

// Queries and controls below must never load a clip just to inspect,
// stop or close it. They use only the current session's name table.
static int find_open_animation(const USC_Char* name) {
    int id = -1;
    const auto result = invoke([&](Session& session) {
        id = session.player.find(animation_name(name));
    });
    return result == USC_SUCCESS ? id : -1;
}

const USC_Char* USC_CALL PluginGetAnimationName(int id) {
    // Return a snapshot. Neither closing the clip on a different thread nor
    // a map reallocation can invalidate it. Trivial TLS avoids a destructor
    // in the module after the caller releases the library.
    static thread_local USC_Char storage[name_capacity]{};
    USC_Char* out = storage;
    out[0] = 0;
    invoke([=](Session& session) {
        const auto& name = session.player.get(id).name;
        if (name.size() < name_capacity) {
            std::copy(name.begin(), name.end(), out);
            out[name.size()] = 0;
        }
    });
    return out;
}

void USC_CALL PluginCloseAnimationName(const USC_Char* name) {
    const int id = find_open_animation(name);
    if (id >= 0) PluginCloseAnimation(id);
}

int USC_CALL PluginGetDeviceTypeName(const USC_Char* name) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginGetDeviceType(id) : -1;
}

int USC_CALL PluginGetDeviceName(const USC_Char* name) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginGetDevice(id) : -1;
}

int USC_CALL PluginGetFrameCountName(const USC_Char* name) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginGetFrameCount(id) : -1;
}

float USC_CALL PluginGetFrameDurationName(const USC_Char* name, int frame) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginGetFrameDuration(id, frame) : 0.0f;
}

float USC_CALL PluginGetTotalDurationName(const USC_Char* name) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginGetTotalDuration(id) : 0.0f;
}

int USC_CALL PluginGetCurrentFrameName(const USC_Char* name) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginGetCurrentFrame(id) : -1;
}

void USC_CALL PluginSetCurrentFrameName(const USC_Char* name, int frame) {
    const int id = find_open_animation(name);
    if (id >= 0) PluginSetCurrentFrame(id, frame);
}

int USC_CALL PluginGetFrameName(const USC_Char* name, int frame, float* seconds, int* colors, int count,
                              int* keys, int key_count) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginGetFrame(id, frame, seconds, colors, count, keys, key_count) : -1;
}

void USC_CALL PluginLoadAnimationName(const USC_Char* name) {
    const int id = PluginOpenAnimation(name);
    if (id >= 0) PluginLoadAnimation(id);
}

void USC_CALL PluginUnloadAnimationName(const USC_Char* name) {
    const int id = find_open_animation(name);
    if (id >= 0) PluginUnloadAnimation(id);
}

void USC_CALL PluginUseForwardChromaEvents(bool enabled) {
    invoke([=](Session& s) { s.forward_events = enabled; });
}

void USC_CALL PluginPlayAnimationName(const USC_Char* name, bool loop) {
    // Never forward a file path. Logical labels can trigger a host event
    // even when there is no corresponding local clip. An unsupported
    // event must not interrupt playback of a valid in-memory animation.
    Text label;
    if (chroma::guarded([&] { label = animation_name(name); }) != USC_SUCCESS) return;
    if (label.find_first_of(USC_TEXT("./\\:")) != Text::npos) {
        const int id = PluginOpenAnimation(name);
        if (id >= 0) PluginPlayAnimationLoop(id, loop);
        return;
    }
    invoke([=](Session& s) {
        if (s.forward_events) chroma::guarded([&] { s.event(name); });
        const int id = s.player.find(label);
        if (id >= 0 && !s.lost) s.player.play(s, s.player.get(id), 0, loop);
    });
}

void USC_CALL PluginPlayAnimationFrameName(const USC_Char* name, int frame, bool loop) {
    const int id = PluginOpenAnimation(name);
    if (id >= 0) PluginPlayAnimationFrame(id, frame, loop);
}

void USC_CALL PluginPreviewFrameName(const USC_Char* name, int frame) {
    const int id = PluginOpenAnimation(name);
    if (id >= 0) PluginPreviewFrame(id, frame);
}

void USC_CALL PluginOverrideFrameDurationName(const USC_Char* name, float seconds) {
    const int id = find_open_animation(name);
    if (id >= 0) PluginOverrideFrameDuration(id, seconds);
}

bool USC_CALL PluginIsPlayingName(const USC_Char* name) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginIsPlaying(id) : false;
}

bool USC_CALL PluginHasAnimationLoopName(const USC_Char* name) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginHasAnimationLoop(id) : false;
}

bool USC_CALL PluginIsAnimationPausedName(const USC_Char* name) {
    const int id = find_open_animation(name);
    return id >= 0 ? PluginIsAnimationPaused(id) : false;
}

void USC_CALL PluginPauseAnimationName(const USC_Char* name) {
    const int id = find_open_animation(name);
    if (id >= 0) PluginPauseAnimation(id);
}

void USC_CALL PluginResumeAnimationName(const USC_Char* name, bool loop) {
    const int id = find_open_animation(name);
    if (id >= 0) PluginResumeAnimation(id, loop);
}

void USC_CALL PluginStopAnimationName(const USC_Char* name) {
    const int id = find_open_animation(name);
    if (id >= 0) PluginStopAnimation(id);
}
