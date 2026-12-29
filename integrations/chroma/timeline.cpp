// In-memory frame sequence and visual transforms for the Unicode Chroma calls.
// https://doc.wyvrn.com/docs/chroma-sdk/chroma-cpp-sdk/#pluginduplicateframes
// Resolve the clip and commit each edit in one session task.
#include "client.h"
#include <algorithm>
#include <bit>

namespace {
using namespace chroma;

template<class Operation>
int change(ClipRef ref, Operation operation) {
    int id = -1;
    const auto status = invoke([&](Session& session) {
        auto& player = session.player;
        id = ref.resolve(player);
        operation(player, player.get(id));
    });
    return status == USC_SUCCESS ? id : -1;
}

// A sequence change keeps both planes and the original frame durations.
// Reserve against the final session quota before constructing the replacement.
// A failed allocation cannot disturb playback or a prepared frame.
template<class Index>
void sequence(Player& player, Clip& clip, size_t count, Index source) {
    player.check_capacity(count, &clip);
    std::deque<Sample> frames;
    for (size_t i = 0; i < count; ++i) {
        const auto& previous = clip.frames.at(source(i));
        auto& next = frames.emplace_back();
        next.seconds = previous.seconds;
        next.colors = previous.colors;
        next.keys = previous.keys;
    }
    clip.replace_frames(std::move(frames));
}

void duplicate_first(ClipRef ref, int count) {
    if (count < 1 || static_cast<size_t>(count) > max_frames) return;
    change(ref, [=](Player& player, Clip& clip) {
        sequence(player, clip, static_cast<size_t>(count), [](size_t) { return size_t{0}; });
    });
}

void duplicate_frames(ClipRef ref, bool mirror) {
    change(ref, [=](Player& player, Clip& clip) {
        const auto count = clip.frames.size();
        sequence(player, clip, 2 * count, [=](size_t i) {
            if (!mirror) return i / 2;
            return i < count ? i : 2 * count - 1 - i;
        });
    });
}

void insert_delay(ClipRef ref, int frame, int delay) {
    if (delay < 1 || static_cast<size_t>(delay) >= max_frames) return;
    change(ref, [=](Player& player, Clip& clip) {
        clip.at(frame);
        const auto at = static_cast<size_t>(frame);
        const auto copies = static_cast<size_t>(delay);
        sequence(player, clip, clip.frames.size() + copies, [=](size_t i) {
            return i <= at + copies ? std::min(i, at) : i - copies;
        });
    });
}

void reduce_frames(ClipRef ref, int n) {
    if (n < 2) return; // A clip must retain at least one frame.
    change(ref, [=](Player& player, Clip& clip) {
        const auto step = static_cast<size_t>(n);
        const auto count = clip.frames.size();
        if (step > count) return;
        // Keep the first n-1 frames of each group, including any partial group.
        sequence(player, clip, count - count / step, [=](size_t i) { return i + i / (step - 1); });
    });
}

void trim_frames(ClipRef ref, int boundary, bool start) {
    if (boundary < 0) return;
    change(ref, [=](Player& player, Clip& clip) {
        const auto count = clip.frames.size();
        const auto index = static_cast<size_t>(boundary);
        if (index >= count) return;
        // The start argument is the number to drop. The end argument
        // is the last frame to keep, inclusive.
        const auto first = start ? index : 0;
        const auto kept = start ? count - first : index + 1;
        if (kept == count) return;
        sequence(player, clip, kept, [=](size_t i) { return first + i; });
    });
}

int reverse_frames(ClipRef ref) {
    return change(ref, [](Player& player, Clip& clip) {
        const auto count = clip.frames.size();
        sequence(player, clip, count, [=](size_t i) { return count - 1 - i; });
    });
}

int mirror_grid(int id, bool vertical) {
    return change(id, [=](Player&, Clip& clip) {
        const int rows = clip.target.rows, cols = clip.target.columns;
        if (vertical && rows == 1) return;
        // The visual plane follows the device canvas. Logical key overrides
        // remain attached to their RZKEY coordinates, even on an 8x24 grid.
        for (auto& sample : clip.frames) {
            auto* data = sample.colors.data();
            for (int row = 0; row < (vertical ? rows / 2 : rows); ++row) {
                auto* line = data + row * cols;
                if (vertical) std::swap_ranges(line, line + cols, data + (rows - 1 - row) * cols);
                else std::reverse(line, line + cols);
            }
            sample.encoded.reset();
        }
    });
}

// Round the three channels independently. The high byte is a key flag,
// not opacity. It must survive even when a key fades to explicit black.
int fade_color(int color, unsigned gain, unsigned span) {
    const auto bits = std::bit_cast<uint32_t>(color);
    uint32_t result = bits & 0xff000000u;
    for (unsigned shift = 0; shift < 24; shift += 8) {
        const unsigned channel = (bits >> shift) & 255u;
        result |= ((channel * gain + span / 2) / span) << shift;
    }
    return std::bit_cast<int>(result);
}

void fade_frames(ClipRef ref, int fade, bool start) {
    if (fade < 0) return;
    change(ref, [=](Player&, Clip& clip) {
        const auto last = static_cast<unsigned>(clip.frames.size() - 1);
        const auto full = static_cast<unsigned>(fade);
        if (full > last) return;
        const auto span = start ? full : last - full;
        // 'fade' is the index at full intensity. A zero-length ramp is a no-op.
        for (unsigned i = 0; i < span; ++i) {
            auto& sample = clip.frames[start ? i : last - i];
            for (int j = 0; j < clip.target.count(); ++j) {
                auto& color = sample.colors[static_cast<size_t>(j)];
                color = fade_color(color, i, span);
            }
            if (clip.target.keyboard()) {
                for (auto& key : sample.keys)
                    if (key & key_flag) key = fade_color(key, i, span);
            }
            sample.encoded.reset();
        }
    });
}
} // namespace

void USC_CALL PluginDuplicateFirstFrame(int id, int count) { duplicate_first(id, count); }
void USC_CALL PluginDuplicateFirstFrameName(const USC_Char* name, int count) { duplicate_first(name, count); }

void USC_CALL PluginDuplicateFrames(int id) { duplicate_frames(id, false); }
void USC_CALL PluginDuplicateFramesName(const USC_Char* name) { duplicate_frames(name, false); }

void USC_CALL PluginDuplicateMirrorFrames(int id) { duplicate_frames(id, true); }
void USC_CALL PluginDuplicateMirrorFramesName(const USC_Char* name) { duplicate_frames(name, true); }

void USC_CALL PluginInsertDelay(int id, int frame, int delay) { insert_delay(id, frame, delay); }
void USC_CALL PluginInsertDelayName(const USC_Char* name, int frame, int delay) {
    insert_delay(name, frame, delay);
}

void USC_CALL PluginReduceFrames(int id, int n) { reduce_frames(id, n); }
void USC_CALL PluginReduceFramesName(const USC_Char* name, int n) { reduce_frames(name, n); }

void USC_CALL PluginTrimStartFrames(int id, int count) { trim_frames(id, count, true); }
void USC_CALL PluginTrimStartFramesName(const USC_Char* name, int count) { trim_frames(name, count, true); }

void USC_CALL PluginTrimEndFrames(int id, int last) { trim_frames(id, last, false); }
void USC_CALL PluginTrimEndFramesName(const USC_Char* name, int last) { trim_frames(name, last, false); }

int USC_CALL PluginReverse(int id) { return reverse_frames(id); }
void USC_CALL PluginReverseAllFrames(int id) { reverse_frames(id); }
void USC_CALL PluginReverseAllFramesName(const USC_Char* name) { reverse_frames(name); }

int USC_CALL PluginMirrorHorizontally(int id) { return mirror_grid(id, false); }
int USC_CALL PluginMirrorVertically(int id) { return mirror_grid(id, true); }

void USC_CALL PluginFadeStartFrames(int id, int fade) { fade_frames(id, fade, true); }
void USC_CALL PluginFadeStartFramesName(const USC_Char* name, int fade) { fade_frames(name, fade, true); }

void USC_CALL PluginFadeEndFrames(int id, int fade) { fade_frames(id, fade, false); }
void USC_CALL PluginFadeEndFramesName(const USC_Char* name, int fade) { fade_frames(name, fade, false); }
