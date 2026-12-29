// Cross-animation edits. See the Unicode SDK's Copy*, AddNonZero* and
// SubtractNonZero* contracts at https://doc.wyvrn.com/docs/chroma-sdk/chroma-cpp-sdk/
// and the layering examples at https://chroma.razer.com/ChromaGuide/.
#include "client.h"
#include "palette.h"

namespace {
using namespace chroma;

// Plain calls address the target timeline and cycle a shorter source.
// An explicit offset (even zero) places a single pass of the source into
// the target. Clip shifted indices at both ends without resizing either clip.
struct Frames {
    std::optional<int> frame{};
    std::optional<int64_t> offset{};

    // CopyKeysColorOffset takes two absolute indices instead of a shift.
    static Frames pair(int source, int target) {
        return {source, int64_t{target} - source};
    }

    template<class F>
    void apply(const Clip& from, Clip& to, F paint) const {
        if (from.target != to.target || from.frames.empty() || to.frames.empty())
            throw Error{USC_INVALID_PARAMETER};
        const int source_count = static_cast<int>(from.frames.size());
        const int target_count = static_cast<int>(to.frames.size());
        const int count = offset ? source_count : target_count;
        const int64_t shift = offset.value_or(0);
        const auto visit = [&](int i) {
            const auto destination = shift + i;
            if (destination < 0 || destination >= target_count) return;
            const auto& source = from.frames[static_cast<size_t>(i % source_count)];
            auto& target = to.frames[static_cast<size_t>(destination)];
            if (paint(source, target)) target.encoded.reset();
        };
        if (frame) {
            if (*frame >= 0 && *frame < count) visit(*frame);
        } else if (&from == &to && shift > 0) {
            // Read each original frame before a self-overlay can overwrite
            // it. Reverse traversal avoids a second clip or serialized data.
            for (int i = count; i > 0; --i) visit(i - 1);
        } else {
            for (int i = 0; i < count; ++i) visit(i);
        }
    }
};

enum class Mask { All, Lit, Black, BothLit, IntoBlack };

bool selected(Mask mask, int source, int target) {
    switch (mask) {
    case Mask::All: return true;
    case Mask::Lit: return source != 0;
    case Mask::Black: return source == 0;
    case Mask::BothLit: return source != 0 && target != 0;
    case Mask::IntoBlack: return source != 0 && target == 0;
    }
    return false;
}

int replace(int, int source) { return source; }

using Blend = int (*)(int target, int source);

void layer(ClipRef source, ClipRef target, Frames frames, Mask mask, Blend blend = replace) {
    invoke([=](Session& session) {
        const auto& from = source.get(session.player);
        auto& to = target.get(session.player);
        const auto& canvas = from.target;
        frames.apply(from, to, [&](const Sample& input, Sample& output) {
            if (mask == Mask::All) {
                // CopyAllKeys also clears stale overrides. Timing and the
                // playback state still belong to the destination clip.
                output.colors = input.colors;
                output.keys = input.keys;
                return true;
            }
            bool changed = false;
            if (canvas.keyboard()) {
                // Apply explicit source keys before editing the background
                // so the target mask sees its original effective color.
                for (size_t i = 0; i < input.keys.size(); ++i) {
                    if (!(input.keys[i] & key_flag)) continue;
                    const int value = input.keys[i] & 0xffffff;
                    const int current = output.key_color(canvas, i);
                    if (selected(mask, value, current)) {
                        output.keys[i] = key_flag | blend(current, value);
                        changed = true;
                    }
                }
            }
            const auto count = static_cast<size_t>(canvas.count());
            for (size_t i = 0; i < count; ++i) {
                const int value = input.colors[i];
                int& current = output.colors[i];
                if (selected(mask, value, current)) {
                    current = blend(current, value);
                    changed = true;
                }
            }
            return changed;
        });
    });
}

void copy_keys(ClipRef source, ClipRef target, Frames frames, const int* keys, int count,
               Mask mask = Mask::All) {
    if (!keys || count < 1 || count > key_plane) return;
    invoke([=](Session& session) {
        const auto& from = source.get(session.player);
        auto& to = target.get(session.player);
        if (!from.target.keyboard()) throw Error{USC_INVALID_PARAMETER};
        // Validate the complete list before changing any destination.
        std::array<size_t, key_plane> positions{};
        const auto length = static_cast<size_t>(count);
        for (size_t i = 0; i < length; ++i) positions[i] = key_index(keys[i]);
        frames.apply(from, to, [&](const Sample& input, Sample& output) {
            bool changed = false;
            for (size_t i = 0; i < length; ++i) {
                const size_t index = positions[i];
                const int value = input.key_color(from.target, index);
                if (selected(mask, value, output.key_color(to.target, index))) {
                    output.keys[index] = key_flag | value;
                    changed = true;
                }
            }
            return changed;
        });
    });
}
} // namespace

void USC_CALL PluginCopyAllKeys(int source, int target, int frame) {
    layer(source, target, {frame}, Mask::All);
}

void USC_CALL PluginCopyAllKeysName(const USC_Char* source, const USC_Char* target, int frame) {
    layer(source, target, {frame}, Mask::All);
}

void USC_CALL PluginCopyNonZeroAllKeys(int source, int target, int frame) {
    layer(source, target, {frame}, Mask::Lit);
}

void USC_CALL PluginCopyNonZeroAllKeysName(const USC_Char* source, const USC_Char* target, int frame) {
    layer(source, target, {frame}, Mask::Lit);
}

void USC_CALL PluginCopyNonZeroAllKeysOffset(int source, int target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::Lit);
}

void USC_CALL PluginCopyNonZeroAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::Lit);
}

void USC_CALL PluginCopyNonZeroAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::Lit);
}

void USC_CALL PluginCopyNonZeroAllKeysAllFramesName(const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::Lit);
}

void USC_CALL PluginCopyNonZeroAllKeysAllFramesOffset(int source, int target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::Lit);
}

void USC_CALL PluginCopyNonZeroAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::Lit);
}

void USC_CALL PluginCopyZeroAllKeys(int source, int target, int frame) {
    layer(source, target, {frame}, Mask::Black);
}

void USC_CALL PluginCopyZeroAllKeysName(const USC_Char* source, const USC_Char* target, int frame) {
    layer(source, target, {frame}, Mask::Black);
}

void USC_CALL PluginCopyZeroAllKeysOffset(int source, int target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::Black);
}

void USC_CALL PluginCopyZeroAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::Black);
}

void USC_CALL PluginCopyZeroAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::Black);
}

void USC_CALL PluginCopyZeroAllKeysAllFramesName(const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::Black);
}

void USC_CALL PluginCopyZeroAllKeysAllFramesOffset(int source, int target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::Black);
}

void USC_CALL PluginCopyZeroAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::Black);
}

void USC_CALL PluginCopyNonZeroTargetAllKeys(int source, int target, int frame) {
    layer(source, target, {frame}, Mask::BothLit);
}

void USC_CALL PluginCopyNonZeroTargetAllKeysName(
    const USC_Char* source, const USC_Char* target, int frame) {
    layer(source, target, {frame}, Mask::BothLit);
}

void USC_CALL PluginCopyNonZeroTargetAllKeysOffset(int source, int target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::BothLit);
}

void USC_CALL PluginCopyNonZeroTargetAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::BothLit);
}

void USC_CALL PluginCopyNonZeroTargetAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::BothLit);
}

void USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesName(const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::BothLit);
}

void USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesOffset(int source, int target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::BothLit);
}

void USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::BothLit);
}

void USC_CALL PluginCopyZeroTargetAllKeys(int source, int target, int frame) {
    layer(source, target, {frame}, Mask::IntoBlack);
}

void USC_CALL PluginCopyZeroTargetAllKeysName(const USC_Char* source, const USC_Char* target, int frame) {
    layer(source, target, {frame}, Mask::IntoBlack);
}

void USC_CALL PluginCopyZeroTargetAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::IntoBlack);
}

void USC_CALL PluginCopyZeroTargetAllKeysAllFramesName(const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::IntoBlack);
}

void USC_CALL PluginCopyNonZeroTargetZeroAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::IntoBlack);
}

void USC_CALL PluginCopyNonZeroTargetZeroAllKeysAllFramesName(
    const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::IntoBlack);
}

void USC_CALL PluginAddNonZeroAllKeys(int source, int target, int frame) {
    layer(source, target, {frame}, Mask::Lit, color::add);
}

void USC_CALL PluginAddNonZeroAllKeysName(const USC_Char* source, const USC_Char* target, int frame) {
    layer(source, target, {frame}, Mask::Lit, color::add);
}

void USC_CALL PluginAddNonZeroAllKeysOffset(int source, int target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::Lit, color::add);
}

void USC_CALL PluginAddNonZeroAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::Lit, color::add);
}

void USC_CALL PluginAddNonZeroAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::Lit, color::add);
}

void USC_CALL PluginAddNonZeroAllKeysAllFramesName(const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::Lit, color::add);
}

void USC_CALL PluginAddNonZeroAllKeysAllFramesOffset(int source, int target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::Lit, color::add);
}

void USC_CALL PluginAddNonZeroAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::Lit, color::add);
}

void USC_CALL PluginAddNonZeroTargetAllKeysOffset(int source, int target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::BothLit, color::add);
}

void USC_CALL PluginAddNonZeroTargetAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::BothLit, color::add);
}

void USC_CALL PluginAddNonZeroTargetAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::BothLit, color::add);
}

void USC_CALL PluginAddNonZeroTargetAllKeysAllFramesName(const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::BothLit, color::add);
}

void USC_CALL PluginAddNonZeroTargetAllKeysAllFramesOffset(int source, int target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::BothLit, color::add);
}

void USC_CALL PluginAddNonZeroTargetAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::BothLit, color::add);
}

void USC_CALL PluginSubtractNonZeroAllKeys(int source, int target, int frame) {
    layer(source, target, {frame}, Mask::Lit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroAllKeysName(const USC_Char* source, const USC_Char* target, int frame) {
    layer(source, target, {frame}, Mask::Lit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroAllKeysOffset(int source, int target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::Lit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::Lit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::Lit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroAllKeysAllFramesName(const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::Lit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroAllKeysAllFramesOffset(int source, int target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::Lit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::Lit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroTargetAllKeysOffset(int source, int target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::BothLit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroTargetAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset) {
    layer(source, target, {frame, offset}, Mask::BothLit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroTargetAllKeysAllFrames(int source, int target) {
    layer(source, target, {}, Mask::BothLit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesName(
    const USC_Char* source, const USC_Char* target) {
    layer(source, target, {}, Mask::BothLit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesOffset(int source, int target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::BothLit, color::subtract);
}

void USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset) {
    layer(source, target, {std::nullopt, offset}, Mask::BothLit, color::subtract);
}

void USC_CALL PluginCopyKeyColor(int source, int target, int frame, int rzkey) {
    copy_keys(source, target, {frame}, &rzkey, 1);
}

void USC_CALL PluginCopyKeyColorName(const USC_Char* source, const USC_Char* target, int frame, int rzkey) {
    copy_keys(source, target, {frame}, &rzkey, 1);
}

void USC_CALL PluginCopyKeyColorOffset(int source, int target, int frame, int rzkey, int offset) {
    copy_keys(source, target, {frame, offset}, &rzkey, 1);
}

void USC_CALL PluginCopyKeyColorAllFrames(int source, int target, int rzkey) {
    copy_keys(source, target, {}, &rzkey, 1);
}

void USC_CALL PluginCopyKeyColorAllFramesName(const USC_Char* source, const USC_Char* target, int rzkey) {
    copy_keys(source, target, {}, &rzkey, 1);
}

void USC_CALL PluginCopyKeyColorAllFramesOffset(int source, int target, int rzkey, int offset) {
    copy_keys(source, target, {std::nullopt, offset}, &rzkey, 1);
}

void USC_CALL PluginCopyKeyColorAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int rzkey, int offset) {
    copy_keys(source, target, {std::nullopt, offset}, &rzkey, 1);
}

void USC_CALL PluginCopyNonZeroKeyColor(int source, int target, int frame, int rzkey) {
    copy_keys(source, target, {frame}, &rzkey, 1, Mask::Lit);
}

void USC_CALL PluginCopyNonZeroKeyColorName(
    const USC_Char* source, const USC_Char* target, int frame, int rzkey) {
    copy_keys(source, target, {frame}, &rzkey, 1, Mask::Lit);
}

void USC_CALL PluginCopyZeroKeyColor(int source, int target, int frame, int rzkey) {
    copy_keys(source, target, {frame}, &rzkey, 1, Mask::Black);
}

void USC_CALL PluginCopyZeroKeyColorName(
    const USC_Char* source, const USC_Char* target, int frame, int rzkey) {
    copy_keys(source, target, {frame}, &rzkey, 1, Mask::Black);
}

void USC_CALL PluginCopyKeysColor(int source, int target, int frame, const int* keys, int count) {
    copy_keys(source, target, {frame}, keys, count);
}

void USC_CALL PluginCopyKeysColorName(
    const USC_Char* source, const USC_Char* target, int frame, const int* keys, int count) {
    copy_keys(source, target, {frame}, keys, count);
}

void USC_CALL PluginCopyKeysColorOffset(
    int source, int target, int source_frame, int target_frame,
    const int* keys, int count) {
    copy_keys(source, target, Frames::pair(source_frame, target_frame), keys, count);
}

void USC_CALL PluginCopyKeysColorOffsetName(
    const USC_Char* source, const USC_Char* target, int source_frame, int target_frame,
    const int* keys, int count) {
    copy_keys(source, target, Frames::pair(source_frame, target_frame), keys, count);
}

void USC_CALL PluginCopyKeysColorAllFrames(int source, int target, const int* keys, int count) {
    copy_keys(source, target, {}, keys, count);
}

void USC_CALL PluginCopyKeysColorAllFramesName(
    const USC_Char* source, const USC_Char* target, const int* keys, int count) {
    copy_keys(source, target, {}, keys, count);
}
