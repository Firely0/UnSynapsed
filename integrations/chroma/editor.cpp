// In-memory animation operations from the public Unicode Chroma API.
// https://doc.wyvrn.com/docs/chroma-sdk/chroma-cpp-sdk/#plugincopyanimation
// Every edit runs on the player's worker. Names here are labels, never
// filesystem requests, and editing alone does not publish any frames.
#include "client.h"
#include <algorithm>

namespace {
using namespace chroma;

// Copy only the editable data. Do not duplicate serialized HTTP bodies,
// timers, idle bindings or a reference to the source.
void duplicate(std::deque<Sample>& out, const Sample& source) {
    auto& sample = out.emplace_back();
    sample.seconds = source.seconds;
    sample.colors = source.colors;
    sample.keys = source.keys;
}

int copy_animation(ClipRef source, const USC_Char* target) {
    int result = -1;
    const auto status = invoke([&](Session& session) {
        auto& player = session.player;
        const auto name = animation_name(target);
        const auto& clip = source.get(player);
        if (clip.name == name) throw Error{USC_INVALID_PARAMETER};
        const int prior = player.find(name);
        player.check_capacity(clip.frames.size(), prior < 0 ? nullptr : &player.get(prior));
        std::deque<Sample> frames;
        for (const auto& frame : clip.frames) duplicate(frames, frame);
        result = player.create(clip.target, name, std::move(frames), prior);
    });
    return status == USC_SUCCESS ? result : -1;
}

void fill_color(ClipRef ref, std::optional<int> index, int color) {
    if (!rgb(color)) return;
    invoke([=](Session& session) {
        auto& clip = ref.get(session.player);
        const auto fill = [&](Sample& sample) {
            std::fill_n(sample.colors.begin(), clip.target.count(), color);
            sample.encoded.reset();
        };
        if (index) fill(clip.at(*index));
        else for (auto& sample : clip.frames) fill(sample);
    });
}

void make_blank(ClipRef ref, int count, float seconds, int color) {
    if (!rgb(color) || count < 1 || static_cast<size_t>(count) > max_frames) return;
    invoke([=](Session& session) {
        check_duration(seconds);
        auto& clip = ref.get(session.player);
        const auto size = static_cast<size_t>(count);
        session.player.check_capacity(size, &clip);
        std::deque<Sample> frames(size);
        for (auto& sample : frames) {
            sample.seconds = seconds;
            std::fill_n(sample.colors.begin(), clip.target.count(), color);
        }
        clip.replace_frames(std::move(frames));
    });
}

void insert_frame(ClipRef ref, int source, int target) {
    invoke([=](Session& session) {
        auto& clip = ref.get(session.player);
        const auto& sample = clip.at(source);
        const auto count = clip.frames.size();
        if (target < 0 || static_cast<size_t>(target) > count) throw Error{USC_INVALID_PARAMETER};
        session.player.check_capacity(count + 1, &clip);
        std::deque<Sample> frames;
        for (size_t i = 0; i <= count; ++i) {
            if (i == static_cast<size_t>(target)) duplicate(frames, sample);
            if (i < count) duplicate(frames, clip.frames[i]);
        }
        clip.replace_frames(std::move(frames));
    });
}

void trim_frame(ClipRef ref, int index) {
    invoke([=](Session& session) {
        auto& clip = ref.get(session.player);
        const auto& removed = clip.at(index);
        if (clip.frames.size() == 1) throw Error{USC_INVALID_PARAMETER};
        std::deque<Sample> frames;
        for (const auto& sample : clip.frames)
            if (&sample != &removed) duplicate(frames, sample);
        clip.replace_frames(std::move(frames));
    });
}

void append_frames(ClipRef source, ClipRef target) {
    invoke([=](Session& session) {
        const auto& from = source.get(session.player);
        auto& to = target.get(session.player);
        // Equal dimensions alone are insufficient, e.g. Link and headset.
        if (from.target != to.target) throw Error{USC_INVALID_PARAMETER};
        session.player.check_capacity(from.frames.size() + to.frames.size(), &to);
        // Snapshot both ranges before the swap, including self-appends.
        // Existing frame indexes stay valid even during playback.
        std::deque<Sample> frames;
        for (const auto& sample : to.frames) duplicate(frames, sample);
        for (const auto& sample : from.frames) duplicate(frames, sample);
        to.frames.swap(frames);
    });
}
} // namespace

int USC_CALL PluginCopyAnimation(int source, const USC_Char* target) {
    return copy_animation(source, target);
}

void USC_CALL PluginCopyAnimationName(const USC_Char* source, const USC_Char* target) {
    copy_animation(source, target);
}

void USC_CALL PluginFillColor(int id, int frame, int color) {
    fill_color(id, frame, color);
}

void USC_CALL PluginFillColorName(const USC_Char* name, int frame, int color) {
    fill_color(name, frame, color);
}

void USC_CALL PluginFillColorAllFrames(int id, int color) {
    fill_color(id, std::nullopt, color);
}

void USC_CALL PluginFillColorAllFramesName(const USC_Char* name, int color) {
    fill_color(name, std::nullopt, color);
}

void USC_CALL PluginMakeBlankFrames(int id, int count, float seconds, int color) {
    make_blank(id, count, seconds, color);
}

void USC_CALL PluginMakeBlankFramesName(const USC_Char* name, int count, float seconds, int color) {
    make_blank(name, count, seconds, color);
}

void USC_CALL PluginInsertFrame(int id, int source_frame, int target_frame) {
    insert_frame(id, source_frame, target_frame);
}

void USC_CALL PluginInsertFrameName(const USC_Char* name, int source_frame, int target_frame) {
    insert_frame(name, source_frame, target_frame);
}

void USC_CALL PluginTrimFrame(int id, int frame) {
    trim_frame(id, frame);
}

void USC_CALL PluginTrimFrameName(const USC_Char* name, int frame) {
    trim_frame(name, frame);
}

void USC_CALL PluginAppendAllFrames(int source, int target) {
    append_frames(source, target);
}

void USC_CALL PluginAppendAllFramesName(const USC_Char* source, const USC_Char* target) {
    append_frames(source, target);
}
