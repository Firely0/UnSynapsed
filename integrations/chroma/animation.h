#pragma once
#include "effects.h"
#include <array>
#include <chrono>
#include <deque>
#include <map>
#include <memory>
#include <optional>
#include <span>
#include <utility>
#include <vector>

namespace chroma {

class Session;
using Clock = std::chrono::steady_clock;

struct Canvas {
    int type;
    int device;
    int rows;
    int columns;
    uint32_t mask;
    int custom;
    int solid;

    bool operator==(const Canvas&) const = default;
    int count() const { return rows * columns; }
    bool keyboard() const { return mask == USC_SUPPORT_KEYBOARD; }
    // Map a logical key_index() result to its background color cell.
    size_t key_pixel(size_t index) const;
    void check(int colors, const int* keys, int key_count) const;
    Frame encode_pixels(const int* colors, const int* keys) const;
};

const Canvas* canvas(int type, int device);
const Canvas& registered(const Session& session, int type, int device);
void check_duration(float seconds);
inline bool rgb(int color) { return color >= 0 && color <= 0xffffff; }

inline constexpr int key_plane = 6 * 22;
inline constexpr int key_flag = 0x01000000;
size_t key_index(int rzkey);

// The largest ABI frame consists of an 8x24 color plane plus 6x22 overrides.
struct Sample {
    float seconds = 0.1f;
    std::array<int, 8 * 24> colors{};
    std::array<int, key_plane> keys{};
    std::optional<Frame> encoded;

    int key_color(const Canvas& target, size_t index) const;
    const Frame& prepare(const Canvas& target);
    Clock::duration interval() const;
};

inline constexpr size_t max_frames = 1024;
inline constexpr size_t max_file_bytes = 10 + max_frames * (4 + sizeof(Sample::colors));
inline constexpr size_t max_editor_bytes = 16 * 1024 * 1024;
inline constexpr size_t name_capacity = 1024; // includes terminating NUL

inline Text animation_name(const USC_Char* name) {
    return checked_text(name, name_capacity, name_capacity - 1, false);
}

// Called synchronously by the opening application, outside the worker
// which owns playback and heartbeats. Editor copies use the host's limits
// and never enter the player's clip table.
std::vector<uint8_t> read_animation_file(Text path);
std::vector<uint8_t> read_editor_file(Text path, uint32_t supported);
void validate_editor_file(std::span<const uint8_t> bytes, uint32_t supported);

struct LastExport;

struct Clip {
    // An idle binding lives with its clip. It cannot outlive an erase
    // or point into another session. Its playhead is independent of edits
    // to the foreground playhead and is hidden from playback queries.
    struct Idle {
        int next = 0;
        Clock::time_point deadline = Clock::time_point::min();
    };
    // Retargeting keeps this clip's ID and label but resets its frames.
    Canvas target;
    std::basic_string<USC_Char> name;
    std::deque<Sample> frames;
    std::optional<Idle> idle;
    int current = 0;
    bool playing = false;
    bool paused = false;
    bool loop = false;
    bool preloading = true;
    // Only explicit file saves can replace their own last unchanged export.
    // Reading, opening or copying a clip grants no overwrite permission.
    std::shared_ptr<LastExport> output;
    Clock::time_point deadline;
    Clock::duration remaining{};

    explicit Clip(const Canvas& surface, Text label, std::deque<Sample>&& data)
        : target(surface), name(label), frames(std::move(data)) {}
    Sample& at(int index);
    void replace_frames(std::deque<Sample>&& data);
    std::vector<uint8_t> export_bytes() const;
    void load();
    void unload();
    void stop();
    void show(Session& session, int index);
};

// Capture on the animation worker, then publish on the calling thread.
// Keep filesystem operations out of the playback and heartbeat loop.
struct Export {
    std::shared_ptr<LastExport> owner;
    std::vector<uint8_t> bytes;
    void capture(Clip& clip);
    void write(Text path);
};

class Player {
    uint32_t idle_enabled = 0;
    uint32_t idle_available() const;
    void restart_idle(uint32_t mask);

public:
    std::map<int, Clip> clips;

    Clip& get(int id);
    int find(Text name) const;
    void check_capacity(size_t count, const Clip* replaced = nullptr) const;
    int create(const Canvas& target, Text name = {}, std::deque<Sample> frames = std::deque<Sample>(1),
               int replacing = -1);
    int open(const Session& session, Text name, std::span<const uint8_t> bytes);
    void append(Clip& clip, Sample sample);
    void set_idle(Clip& clip);
    void use_idle(uint32_t mask, bool enabled);
    void stop(uint32_t mask);
    void take_over(uint32_t mask);
    void play(Session& session, Clip& clip, int frame, bool loop);
    Clock::time_point next_frame() const;
    void advance(Session& session);
};

// Resolve the selector inside the same worker task as the edit. Concurrent
// replacement can never redirect a stale ID to an unrelated animation.
class ClipRef {
    int id = -1;
    const USC_Char* name = nullptr;

public:
    ClipRef(int value) : id(value) {}
    ClipRef(const USC_Char* label) : name(label) {}
    int resolve(const Player& player) const { return name ? player.find(animation_name(name)) : id; }
    Clip& get(Player& player) const { return player.get(resolve(player)); }
};

enum class KeyMask { All, Black, Lit };
void set_keys(ClipRef ref, std::optional<int> frame, const int* keys, int count, int color,
              KeyMask mask = KeyMask::All);

// Construct a bounded set under the API gate. Only the calling thread
// reads files. Selection and playback run on the existing session worker.
class Composite {
    struct Member {
        uint32_t mask;
        std::basic_string<USC_Char> name;
        int id;
        std::vector<uint8_t> bytes;
    };
    std::vector<Member> members;

public:
    enum class Action { Load, Play, Stop, Unload, Close };
    void select(const Session& session, Text base);
    void read();
    void apply(Session& session, Action action, bool loop);
};

} // namespace chroma
