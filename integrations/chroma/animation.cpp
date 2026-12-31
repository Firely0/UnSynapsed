// Bounded animation player. Decoding, editing, playback and HTTP traffic
// run on the session's existing worker. No callbacks or timer threads.
#include "client.h"
#include <algorithm>
#include <bit>
#include <cstring>
#include <iterator>
#include <limits>

namespace chroma {
namespace {
constexpr Canvas surfaces[] = {
    {USC_1D, USC_1D_LINK, 1, 5, USC_SUPPORT_LINK, USC_LINK_CUSTOM, USC_LINK_STATIC},
    {USC_1D, USC_1D_HEADSET, 1, 5, USC_SUPPORT_HEADSET, USC_HEADSET_CUSTOM, USC_HEADSET_STATIC},
    {USC_1D, USC_1D_MOUSEPAD, 1, 15, USC_SUPPORT_MOUSEPAD, USC_MOUSEPAD_CUSTOM, USC_MOUSEPAD_STATIC},
    {USC_2D, USC_2D_KEYBOARD, 6, 22, USC_SUPPORT_KEYBOARD, USC_KEYBOARD_CUSTOM, USC_KEYBOARD_STATIC},
    {USC_2D, USC_2D_KEYPAD, 4, 5, USC_SUPPORT_KEYPAD, USC_KEYPAD_CUSTOM, USC_KEYPAD_STATIC},
    {USC_2D, USC_2D_MOUSE, 9, 7, USC_SUPPORT_MOUSE, USC_MOUSE_CUSTOM2, USC_MOUSE_STATIC2},
    {USC_2D, USC_2D_KEYBOARD_EXTENDED, 8, 24, USC_SUPPORT_KEYBOARD, USC_KEYBOARD_CUSTOM2, USC_KEYBOARD_STATIC}
};

constexpr size_t max_clips = 64;
constexpr size_t max_total = 2048;
static_assert(sizeof(int) == sizeof(uint32_t));

size_t offset(int row, int column, int rows, int columns) {
    if (row < 0 || row >= rows || column < 0 || column >= columns) throw Error{USC_INVALID_PARAMETER};
    return static_cast<size_t>(row * columns + column);
}

float file_seconds(uint32_t raw) {
    // For nonnegative IEEE-754 values the unsigned bits have the same
    // ordering. Exclude negative values, infinities and signaling NaNs
    // before doing any floating-point arithmetic on untrusted input.
    static_assert(sizeof(float) == 4 && std::numeric_limits<float>::is_iec559);
    if (raw != 0x80000000u && raw > std::bit_cast<uint32_t>(3600.f)) throw Error{USC_INVALID_DATA};
    // Preserve every accepted sample, including signed zero, for queries
    // and file export. Sample::interval still limits display updates.
    return std::bit_cast<float>(raw);
}

std::chrono::nanoseconds file_duration(float seconds) {
    // The host counts a minimum 33 ms against its one-hour playback
    // budget. Do not use the shorter source value to bypass that limit.
    const auto bits = std::bit_cast<uint32_t>(seconds);
    if (bits == 0x80000000u || bits <= std::bit_cast<uint32_t>(0.033f))
        return std::chrono::milliseconds(33);
    // As in the host importer, keep exact millisecond boundaries when
    // they round-trip through the file's float. For example 750 frames
    // of 4.8f must fit exactly within the one-hour limit.
    const std::chrono::duration<double> value(seconds);
    const auto ms = std::chrono::round<std::chrono::milliseconds>(value);
    // Duration::as_secs_f32 can also encode the integer part and the
    // fractional part in two steps. The Rust reader recognizes both.
    const float split = static_cast<float>(ms.count() / 1000)
        + static_cast<float>(ms.count() % 1000) / 1000.f;
    if (std::chrono::duration<float>(ms).count() == seconds || split == seconds) return ms;
    return std::chrono::round<std::chrono::nanoseconds>(value);
}

Sample make_sample(const Canvas& target, float seconds, const int* colors, int count,
                   const int* keys = nullptr, int key_count = 0) {
    if (!colors) throw Error{USC_INVALID_PARAMETER};
    check_duration(seconds);
    target.check(count, keys, key_count);
    Sample sample;
    sample.seconds = seconds;
    std::copy_n(colors, count, sample.colors.begin());
    if (keys) std::copy_n(keys, key_count, sample.keys.begin());
    // Validate all pixels before committing an edit. No borrowed pointers
    // survive the call, including when a frame is currently being played.
    sample.prepare(target);
    return sample;
}

} // namespace

void check_duration(float seconds) {
    // Also reject signaling NaNs without floating-point operations.
    const auto value = std::bit_cast<uint32_t>(seconds);
    if (value == 0 || value > std::bit_cast<uint32_t>(3600.f))
        throw Error{USC_INVALID_PARAMETER};
}

const Canvas* canvas(int type, int device) {
    for (const auto& surface : surfaces)
        if (surface.type == type && surface.device == device) return &surface;
    return nullptr;
}

const Canvas& registered(const Session& session, int type, int device) {
    const auto target = canvas(type, device);
    if (!target || !(target->mask & session.supported)) throw Error{USC_INVALID_PARAMETER};
    return *target;
}

void Canvas::check(int colors, const int* keys, int key_count) const {
    if (colors != count() || (keys ? !keyboard() || key_count != key_plane : key_count != 0))
        throw Error{USC_INVALID_PARAMETER};
}

Frame Canvas::encode_pixels(const int* colors, const int* keys) const {
    if (!colors || (keys && !keyboard())) throw Error{USC_INVALID_PARAMETER};
    if (keyboard() && custom == USC_KEYBOARD_CUSTOM2) {
        USC_KeyboardExtended data{};
        std::memcpy(data.color, colors, sizeof data.color);
        if (keys) std::memcpy(data.key, keys, sizeof data.key);
        return encode(mask, custom, &data);
    }
    if (keys) {
        USC_KeyboardKeys data;
        std::memcpy(data.color, colors, sizeof data.color);
        std::memcpy(data.key, keys, sizeof data.key);
        return encode(mask, USC_KEYBOARD_CUSTOM_KEY, &data);
    }
    return encode(mask, custom, colors);
}

size_t key_index(int rzkey) {
    if (rzkey < 0) throw Error{USC_INVALID_PARAMETER};
    return offset(rzkey >> 8, rzkey & 255, 6, 22);
}

size_t Canvas::key_pixel(size_t index) const {
    if (!keyboard() || index >= key_plane) throw Error{USC_INVALID_PARAMETER};
    // Both layouts use a 6x22 key plane. The extended color grid adds
    // one cell around each edge, including the top and left.
    const size_t border = custom == USC_KEYBOARD_CUSTOM2 ? 1 : 0;
    return (index / 22 + border) * static_cast<size_t>(columns) + index % 22 + border;
}

int Sample::key_color(const Canvas& target, size_t index) const {
    const size_t cell = target.key_pixel(index);
    const int key = keys[index];
    return (key & key_flag) ? key & 0xffffff : colors[cell];
}

const Frame& Sample::prepare(const Canvas& target) {
    if (!encoded) encoded = target.encode_pixels(colors.data(), target.keyboard() ? keys.data() : nullptr);
    return *encoded;
}

Clock::duration Sample::interval() const {
    // Keep the requested duration intact for queries. Bound the rate of
    // automatic updates even if a game supplies sub-millisecond durations.
    return std::chrono::ceil<Clock::duration>(
        std::chrono::duration<double>(std::max(1.0 / 30, static_cast<double>(seconds))));
}

Sample& Clip::at(int index) {
    if (index < 0 || static_cast<size_t>(index) >= frames.size()) throw Error{USC_INVALID_PARAMETER};
    return frames[static_cast<size_t>(index)];
}

void Clip::replace_frames(std::deque<Sample>&& data) {
    // Only a fully prepared replacement can interrupt the current clip.
    frames.swap(data);
    stop();
    idle.reset();
    current = 0;
}

void Clip::load() {
    // Roll back just the new encodings on allocation failure. A clip can
    // have a mix of prepared, edited and never displayed frames.
    std::array<Sample*, max_frames> added;
    size_t count = 0;
    try {
        for (auto& sample : frames) {
            if (sample.encoded) continue;
            sample.prepare(target);
            added[count++] = &sample;
        }
    } catch (...) {
        while (count) added[--count]->encoded.reset();
        throw;
    }
}

void Clip::unload() {
    stop();
    idle.reset();
    for (auto& sample : frames) sample.encoded.reset();
}

void Clip::stop() {
    playing = paused = loop = false;
}

void Clip::show(Session& session, int index) {
    auto& sample = at(index);
    session.publish(sample.prepare(target));
    current = index;
    // No catch-up bursts if local I/O was slow.
    deadline = Clock::now() + sample.interval();
}

Clip& Player::get(int id) {
    const auto iter = clips.find(id);
    if (iter == clips.end()) throw Error{USC_NOT_FOUND};
    return iter->second;
}

int Player::find(Text name) const {
    if (!name.empty())
        for (const auto& [id, clip] : clips)
            if (clip.name == name) return id;
    return -1;
}

void Player::check_capacity(size_t count, const Clip* replaced) const {
    if (!count || count > max_frames || (!replaced && clips.size() >= max_clips))
        throw Error{USC_NOT_ENOUGH_MEMORY};
    size_t total = count;
    for (const auto& entry : clips)
        if (&entry.second != replaced) total += entry.second.frames.size();
    if (total > max_total) throw Error{USC_NOT_ENOUGH_MEMORY};
}

int Player::create(const Canvas& target, Text name, std::deque<Sample> frames, int replacing) {
    // Serialized by the API gate across session lifetimes. Stale IDs cannot
    // accidentally address a new clip after UnInit followed by a fresh Init.
    static int next_id = 0;
    if (next_id == std::numeric_limits<int>::max()) throw Error{USC_NOT_ENOUGH_MEMORY};
    auto old = clips.find(replacing);
    check_capacity(frames.size(), old == clips.end() ? nullptr : &old->second);
    // Reserve the new ID, name and node before closing the previous
    // target. A failed allocation leaves its data and playback intact.
    if (!clips.try_emplace(next_id + 1, target, name, std::move(frames)).second)
        throw Error{USC_FAILURE};
    if (old != clips.end()) clips.erase(old);
    return ++next_id;
}

namespace {

// Version 1 uses a ten-byte header followed by fixed-size row-major
// planes. Share the exact same validation for playback and editor copies.
class AnimationInput {
    std::span<const uint8_t> bytes;

    uint32_t word() {
        if (bytes.size() < 4) throw Error{USC_INVALID_DATA};
        const uint32_t value = uint32_t{bytes[0]} | (uint32_t{bytes[1]} << 8)
            | (uint32_t{bytes[2]} << 16) | (uint32_t{bytes[3]} << 24);
        bytes = bytes.subspan(4);
        return value;
    }

public:
    const Canvas* target;
    size_t count;

    AnimationInput(std::span<const uint8_t> data, uint32_t supported, size_t frame_limit)
        : bytes(data) {
        if (bytes.size() < 10 || bytes.size() > max_editor_bytes || word() != 1)
            throw Error{USC_INVALID_DATA};
        target = canvas(bytes[0], bytes[1]);
        if (!target || !(target->mask & supported)) throw Error{USC_INVALID_PARAMETER};
        bytes = bytes.subspan(2);
        count = word();
        const size_t stride = 4 * (1 + static_cast<size_t>(target->count()));
        if (!count || count > frame_limit || bytes.size() != count * stride)
            throw Error{USC_INVALID_DATA};
    }

    // An editor transfer validates even the last reserved byte before
    // transmitting anything. It needs no second copy of the color planes.
    void read(std::deque<Sample>* frames) {
        std::chrono::nanoseconds duration{};
        for (size_t index = 0; index < count; ++index) {
            const float seconds = file_seconds(word());
            duration += file_duration(seconds);
            if (duration > std::chrono::hours(1)) throw Error{USC_INVALID_DATA};
            auto* frame = frames ? &frames->emplace_back() : nullptr;
            if (frame) frame->seconds = seconds;
            for (int i = 0; i < target->count(); ++i) {
                const uint32_t color = word();
                if (color > 0xffffff) throw Error{USC_INVALID_DATA};
                if (frame) frame->colors[i] = static_cast<int>(color);
            }
        }
    }
};

} // namespace

void validate_editor_file(std::span<const uint8_t> bytes, uint32_t supported) {
    AnimationInput(bytes, supported, 32768).read(nullptr);
}

int Player::open(const Session& session, Text name, std::span<const uint8_t> bytes) {
    AnimationInput input(bytes, session.supported, max_frames);
    if (find(name) >= 0) throw Error{USC_INVALID_PARAMETER};
    check_capacity(input.count);
    std::deque<Sample> frames;
    input.read(&frames);
    return create(*input.target, name, std::move(frames));
}

// Version 1 has just one color plane. Bake effective key colors into a
// private copy, preserving the editable clip and any extended border.
std::vector<uint8_t> Clip::export_bytes() const {
    std::vector<uint8_t> bytes;
    bytes.reserve(10 + frames.size() * 4 * (1 + static_cast<size_t>(target.count())));
    const auto word = [&](uint32_t n) {
        for (int shift = 0; shift < 32; shift += 8) bytes.push_back(static_cast<uint8_t>(n >> shift));
    };
    word(1);
    bytes.push_back(static_cast<uint8_t>(target.type));
    bytes.push_back(static_cast<uint8_t>(target.device));
    word(static_cast<uint32_t>(frames.size()));
    std::chrono::nanoseconds duration{};
    for (const auto& frame : frames) {
        auto colors = frame.colors;
        if (target.keyboard()) {
            for (size_t i = 0; i < frame.keys.size(); ++i)
                if (frame.keys[i] & key_flag) colors[target.key_pixel(i)] = frame.keys[i] & 0xffffff;
        }
        const float seconds = file_seconds(std::bit_cast<uint32_t>(frame.seconds));
        duration += file_duration(seconds);
        if (duration > std::chrono::hours(1)) throw Error{USC_INVALID_DATA};
        word(std::bit_cast<uint32_t>(seconds));
        for (int i = 0; i < target.count(); ++i) word(static_cast<uint32_t>(colors[i]));
    }
    return bytes;
}

void Player::append(Clip& clip, Sample sample) {
    check_capacity(clip.frames.size() + 1, &clip);
    clip.frames.push_back(std::move(sample));
}

void Player::set_idle(Clip& clip) {
    if (clip.idle) return;
    if (clip.preloading) clip.load();
    for (auto& entry : clips)
        if (entry.second.target.mask == clip.target.mask) entry.second.idle.reset();
    clip.idle.emplace();
}

void Player::restart_idle(uint32_t mask) {
    for (auto& entry : clips) {
        auto& clip = entry.second;
        if (clip.idle && (clip.target.mask & mask)) clip.idle.emplace();
    }
}

void Player::use_idle(uint32_t mask, bool enabled) {
    if (enabled) {
        idle_enabled |= mask;
    } else {
        idle_enabled &= ~mask;
        restart_idle(mask);
    }
}

uint32_t Player::idle_available() const {
    // A paused animation keeps its last frame until resume or stop.
    uint32_t mask = idle_enabled;
    if (mask) {
        for (const auto& entry : clips) {
            const auto& clip = entry.second;
            if (clip.playing || clip.paused) mask &= ~clip.target.mask;
        }
    }
    return mask;
}

void Player::stop(uint32_t mask) {
    for (auto& entry : clips)
        if (entry.second.target.mask & mask) entry.second.stop();
}

void Player::take_over(uint32_t mask) {
    // A direct paint, preview or full stop must stay visible until the
    // client explicitly re-enables idle playback on this class.
    stop(mask);
    use_idle(mask, false);
}

void Player::play(Session& session, Clip& clip, int frame, bool loop) {
    if (clip.preloading) {
        clip.at(frame); // Reject an invalid start before preparing other frames.
        clip.load();
    }
    // Replace the previous animation on this class only once the new
    // animation's first frame has reached the host.
    clip.show(session, frame);
    stop(clip.target.mask);
    // Restart the assigned idle clip from frame zero when the foreground
    // animation finishes. A failed first frame leaves the idle intact.
    restart_idle(clip.target.mask);
    clip.playing = true;
    clip.loop = loop;
}

Clock::time_point Player::next_frame() const {
    auto next = Clock::time_point::max();
    const auto available = idle_available();
    for (const auto& entry : clips) {
        const auto& clip = entry.second;
        if (clip.playing) next = std::min(next, clip.deadline);
        if (clip.idle && (available & clip.target.mask)) next = std::min(next, clip.idle->deadline);
    }
    return next;
}

void Player::advance(Session& session) {
    for (auto& entry : clips) {
        auto& clip = entry.second;
        if (!clip.playing || Clock::now() < clip.deadline) continue;
        int index = clip.current + 1;
        if (index == static_cast<int>(clip.frames.size())) {
            if (!clip.loop) {
                clip.stop();
                continue;
            }
            index = 0;
        }
        try {
            clip.show(session, index);
        } catch (...) {
            clip.stop();
            throw;
        }
    }

    const auto available = idle_available();
    if (!available) return;
    for (auto& entry : clips) {
        auto& clip = entry.second;
        if (!clip.idle || !(available & clip.target.mask) || Clock::now() < clip.idle->deadline) continue;
        auto& idle = *clip.idle;
        try {
            auto& sample = clip.at(idle.next);
            session.publish(sample.prepare(clip.target));
            idle.deadline = Clock::now() + sample.interval();
            if (++idle.next == static_cast<int>(clip.frames.size())) idle.next = 0;
        } catch (...) {
            // Do not spin or keep retrying a rejected idle publication.
            use_idle(clip.target.mask, false);
            throw;
        }
    }
}

} // namespace chroma

namespace {
using namespace chroma;

template<class T, class F>
T query(T failure, F call) {
    T value = failure;
    return invoke([&](Session& session) { value = call(session); }) == USC_SUCCESS ? value : failure;
}

template<class F>
int edit(ClipRef ref, F call) {
    return query(-1, [&](Session& session) {
        const int id = ref.resolve(session.player);
        call(session.player.get(id));
        return id;
    });
}

size_t pixel(const Canvas& target, int type, int row, int column) {
    if (target.type != type) throw Error{USC_INVALID_PARAMETER};
    return offset(row, column, target.rows, target.columns);
}

int get_pixel(ClipRef ref, int frame, int type, int row, int column) {
    return query(-1, [=](Session& s) {
        auto& clip = ref.get(s.player);
        return clip.at(frame).colors[pixel(clip.target, type, row, column)];
    });
}

void set_pixel(ClipRef ref, int frame, int type, int row, int column, int color) {
    if (!rgb(color)) return;
    edit(ref, [=](Clip& clip) {
        auto& sample = clip.at(frame);
        sample.colors[pixel(clip.target, type, row, column)] = color;
        sample.encoded.reset();
    });
}

} // namespace

namespace chroma {
void set_keys(ClipRef ref, std::optional<int> frame, const int* keys, int count, int color, KeyMask mask) {
    // Some callers supply the override bit themselves, including for black.
    if (!keys || count < 1 || count > key_plane || !rgb(color & ~key_flag)) return;
    edit(ref, [=](Clip& clip) {
        if (!clip.target.keyboard()) throw Error{USC_INVALID_PARAMETER};
        auto* single = frame ? &clip.at(*frame) : nullptr;
        // Validate every key before changing even the first frame.
        std::array<size_t, key_plane> positions{};
        const size_t length = static_cast<size_t>(count);
        for (size_t i = 0; i < length; ++i) positions[i] = key_index(keys[i]);
        const auto apply = [&](Sample& sample) {
            for (size_t i = 0; i < length; ++i) {
                const size_t key = positions[i];
                if (mask != KeyMask::All) {
                    const bool lit = sample.key_color(clip.target, key) != 0;
                    if (lit != (mask == KeyMask::Lit)) continue;
                }
                sample.keys[key] = key_flag | color;
            }
            sample.encoded.reset();
        };
        if (single) {
            apply(*single);
        } else {
            for (auto& sample : clip.frames) apply(sample);
        }
    });
}
} // namespace chroma

int USC_CALL PluginCreateAnimationInMemory(int type, int device) {
    return query(-1, [=](Session& s) { return s.player.create(registered(s, type, device)); });
}

int USC_CALL PluginCloseAnimation(int id) {
    return query(-1, [=](Session& s) { return s.player.clips.erase(id) ? id : -1; });
}

void USC_CALL PluginCloseAll() {
    invoke([](Session& s) {
        s.player.clips.clear();
        s.player.use_idle(USC_SUPPORT_ALL, false);
    });
}

int USC_CALL PluginResetAnimation(int id) {
    return edit(id, [](Clip& clip) { clip.replace_frames(std::deque<Sample>(1)); });
}

int USC_CALL PluginGetAnimationCount() {
    return query(-1, [](Session& s) { return static_cast<int>(s.player.clips.size()); });
}

int USC_CALL PluginGetAnimationId(int index) {
    return query(-1, [=](Session& s) {
        const auto& clips = s.player.clips;
        if (index < 0 || static_cast<size_t>(index) >= clips.size()) return -1;
        return std::next(clips.begin(), index)->first;
    });
}

int USC_CALL PluginGetPlayingAnimationCount() {
    return query(-1, [](Session& s) {
        int count = 0;
        for (const auto& entry : s.player.clips)
            if (entry.second.playing) ++count;
        return count;
    });
}

int USC_CALL PluginGetPlayingAnimationId(int index) {
    return query(-1, [=](Session& s) {
        int position = 0;
        for (const auto& entry : s.player.clips)
            if (entry.second.playing && position++ == index) return entry.first;
        return -1;
    });
}

int USC_CALL PluginGetDeviceType(int id) {
    return query(-1, [=](Session& s) { return s.player.get(id).target.type; });
}

int USC_CALL PluginGetDevice(int id) {
    return query(-1, [=](Session& s) { return s.player.get(id).target.device; });
}

int USC_CALL PluginSetDevice(int id, int type, int device) {
    return query(-1, [=](Session& s) {
        auto& clip = s.player.get(id);
        const auto& target = registered(s, type, device);
        if (clip.target != target) {
            // Replacing a nonempty clip with a single frame always fits.
            // Allocate before interrupting playback or changing the layout.
            clip.replace_frames(std::deque<Sample>(1));
            clip.target = target;
        }
        return id;
    });
}

int USC_CALL PluginGetFrameCount(int id) {
    return query(-1, [=](Session& s) { return static_cast<int>(s.player.get(id).frames.size()); });
}

float USC_CALL PluginGetFrameDuration(int id, int frame) {
    return query(0.0f, [=](Session& s) { return s.player.get(id).at(frame).seconds; });
}

float USC_CALL PluginGetTotalDuration(int id) {
    return query(0.0f, [=](Session& s) {
        double sum = 0;
        for (const auto& sample : s.player.get(id).frames) sum += sample.seconds;
        return static_cast<float>(sum);
    });
}

int USC_CALL PluginOverrideFrameDuration(int id, float seconds) {
    return edit(id, [=](Clip& clip) {
        check_duration(seconds);
        for (auto& sample : clip.frames) sample.seconds = seconds;
        const auto interval = clip.frames.front().interval();
        if (clip.playing) clip.deadline = Clock::now() + interval;
        if (clip.paused) clip.remaining = interval;
        if (clip.idle && clip.idle->deadline != Clock::time_point::min())
            clip.idle->deadline = Clock::now() + interval;
    });
}

int USC_CALL PluginGetCurrentFrame(int id) {
    return query(-1, [=](Session& s) { return s.player.get(id).current; });
}

void USC_CALL PluginSetCurrentFrame(int id, int frame) {
    invoke([=](Session& s) {
        auto& clip = s.player.get(id);
        if (clip.playing) {
            clip.show(s, frame);
        } else {
            const auto interval = clip.at(frame).interval();
            clip.current = frame;
            clip.remaining = interval;
        }
    });
}

int USC_CALL PluginAddFrame(int id, float seconds, const int* colors, int count) {
    return query(-1, [=](Session& s) {
        auto& clip = s.player.get(id);
        s.player.append(clip, make_sample(clip.target, seconds, colors, count));
        return id;
    });
}

static int update_frame(ClipRef ref, int frame, float seconds, const int* colors, int count,
                        const int* keys, int key_count) {
    return edit(ref, [=](Clip& clip) {
        auto& sample = clip.at(frame);
        sample = make_sample(clip.target, seconds, colors, count, keys, key_count);
    });
}

int USC_CALL PluginUpdateFrame(int id, int frame, float seconds, const int* colors, int count,
                               const int* keys, int key_count) {
    return update_frame(id, frame, seconds, colors, count, keys, key_count);
}

int USC_CALL PluginUpdateFrameName(const USC_Char* name, int frame, float seconds,
                                   const int* colors, int count, const int* keys, int key_count) {
    return update_frame(name, frame, seconds, colors, count, keys, key_count);
}

int USC_CALL PluginGetFrame(int id, int frame, float* seconds, int* colors, int count,
                            int* keys, int key_count) {
    return edit(id, [=](Clip& clip) {
        const auto& sample = clip.at(frame);
        if (!seconds || !colors) throw Error{USC_INVALID_PARAMETER};
        clip.target.check(count, keys, key_count);
        std::copy_n(sample.colors.begin(), count, colors);
        if (keys) std::copy_n(sample.keys.begin(), key_count, keys);
        *seconds = sample.seconds;
    });
}

int USC_CALL PluginGet1DColor(int id, int frame, int led) {
    return get_pixel(id, frame, USC_1D, 0, led);
}

int USC_CALL PluginGet2DColor(int id, int frame, int row, int column) {
    return get_pixel(id, frame, USC_2D, row, column);
}

void USC_CALL PluginSet1DColor(int id, int frame, int led, int color) {
    set_pixel(id, frame, USC_1D, 0, led, color);
}

void USC_CALL PluginSet2DColor(int id, int frame, int row, int column, int color) {
    set_pixel(id, frame, USC_2D, row, column, color);
}

int USC_CALL PluginGet1DColorName(const USC_Char* name, int frame, int led) {
    return get_pixel(name, frame, USC_1D, 0, led);
}

int USC_CALL PluginGet2DColorName(const USC_Char* name, int frame, int row, int column) {
    return get_pixel(name, frame, USC_2D, row, column);
}

void USC_CALL PluginSet1DColorName(const USC_Char* name, int frame, int led, int color) {
    set_pixel(name, frame, USC_1D, 0, led, color);
}

void USC_CALL PluginSet2DColorName(const USC_Char* name, int frame, int row, int column, int color) {
    set_pixel(name, frame, USC_2D, row, column, color);
}

static int get_key(ClipRef ref, int frame, int rzkey) {
    return query(-1, [=](Session& s) {
        auto& clip = ref.get(s.player);
        return clip.at(frame).key_color(clip.target, key_index(rzkey));
    });
}

int USC_CALL PluginGetKeyColor(int id, int frame, int rzkey) {
    return get_key(id, frame, rzkey);
}

int USC_CALL PluginGetKeyColorName(const USC_Char* name, int frame, int rzkey) {
    return get_key(name, frame, rzkey);
}

void USC_CALL PluginSetKeyColor(int id, int frame, int rzkey, int color) {
    set_keys(id, frame, &rzkey, 1, color);
}

void USC_CALL PluginSetKeysColor(int id, int frame, const int* rzkeys, int count, int color) {
    set_keys(id, frame, rzkeys, count, color);
}

void USC_CALL PluginSetKeyColorAllFrames(int id, int rzkey, int color) {
    set_keys(id, std::nullopt, &rzkey, 1, color);
}

void USC_CALL PluginSetKeysColorAllFrames(int id, const int* rzkeys, int count, int color) {
    set_keys(id, std::nullopt, rzkeys, count, color);
}

void USC_CALL PluginSetKeyColorName(const USC_Char* name, int frame, int rzkey, int color) {
    set_keys(name, frame, &rzkey, 1, color);
}

void USC_CALL PluginSetKeysColorName(const USC_Char* name, int frame, const int* rzkeys, int count, int color) {
    set_keys(name, frame, rzkeys, count, color);
}

void USC_CALL PluginSetKeyColorAllFramesName(const USC_Char* name, int rzkey, int color) {
    set_keys(name, std::nullopt, &rzkey, 1, color);
}

void USC_CALL PluginSetKeysColorAllFramesName(const USC_Char* name, const int* rzkeys, int count, int color) {
    set_keys(name, std::nullopt, rzkeys, count, color);
}

int USC_CALL PluginLoadAnimation(int id) {
    return edit(id, [](Clip& clip) { clip.load(); });
}

void USC_CALL PluginUsePreloading(int id, bool flag) {
    edit(id, [=](Clip& clip) { clip.preloading = flag; });
}

void USC_CALL PluginUsePreloadingName(const USC_Char* name, bool flag) {
    edit(name, [=](Clip& clip) { clip.preloading = flag; });
}

int USC_CALL PluginUnloadAnimation(int id) {
    return edit(id, [](Clip& clip) { clip.unload(); });
}

int USC_CALL PluginPlayAnimation(int id) {
    return query(-1, [=](Session& s) {
        s.player.play(s, s.player.get(id), 0, false);
        return id;
    });
}

int USC_CALL PluginPreviewFrame(int id, int frame) {
    return query(-1, [=](Session& s) {
        auto& clip = s.player.get(id);
        clip.show(s, frame);
        s.player.take_over(clip.target.mask);
        return id;
    });
}

void USC_CALL PluginPlayAnimationLoop(int id, bool loop) {
    PluginPlayAnimationFrame(id, 0, loop);
}

void USC_CALL PluginPlayAnimationFrame(int id, int frame, bool loop) {
    invoke([=](Session& s) { s.player.play(s, s.player.get(id), frame, loop); });
}

bool USC_CALL PluginIsPlaying(int id) {
    return query(false, [=](Session& s) { return s.player.get(id).playing; });
}

bool USC_CALL PluginIsPlayingType(int type, int device) {
    return query(false, [=](Session& s) {
        const auto& target = registered(s, type, device);
        for (const auto& entry : s.player.clips)
            if (entry.second.playing && entry.second.target.mask == target.mask) return true;
        return false;
    });
}

bool USC_CALL PluginHasAnimationLoop(int id) {
    return query(false, [=](Session& s) { return s.player.get(id).loop; });
}

bool USC_CALL PluginIsAnimationPaused(int id) {
    return query(false, [=](Session& s) { return s.player.get(id).paused; });
}

void USC_CALL PluginPauseAnimation(int id) {
    edit(id, [](Clip& clip) {
        if (!clip.playing) return;
        clip.remaining = std::max(Clock::duration::zero(), clip.deadline - Clock::now());
        clip.playing = false;
        clip.paused = true;
    });
}

void USC_CALL PluginResumeAnimation(int id, bool loop) {
    invoke([=](Session& s) {
        auto& clip = s.player.get(id);
        if (!clip.paused) return;
        s.player.play(s, clip, clip.current, loop);
        clip.deadline = Clock::now() + clip.remaining;
    });
}

int USC_CALL PluginStopAnimation(int id) {
    return edit(id, [](Clip& clip) { clip.stop(); });
}

void USC_CALL PluginStopAnimationType(int type, int device) {
    invoke([=](Session& s) { s.player.stop(registered(s, type, device).mask); });
}

void USC_CALL PluginStopAll() {
    invoke([](Session& s) { s.player.take_over(USC_SUPPORT_ALL); });
}
