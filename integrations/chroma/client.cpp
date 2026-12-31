// One worker owns the opt-in session, including the heartbeat.
// Nothing runs at library load. Client calls are synchronous and serialized.
#include "client.h"
#include <algorithm>
#include <bit>
#include <chrono>
#include <cstring>
#include <functional>
#include <iterator>
#include <mutex>
#include <semaphore>
#include <thread>
#ifndef _WIN32
#include <dlfcn.h>
#include <time.h>
#endif

namespace {
using namespace chroma;
using namespace std::chrono_literals;

#ifdef UNSYNAPSED_CHROMA_TEST
uint16_t discovery = 0;
#else
constexpr uint16_t discovery = 54235;
#endif

constexpr const char* root = "/razer/chromasdk";

// Do not call application code from the worker, from a window callback,
// or with the session gate held. A callback can detach itself. A caller
// on another thread can detach and wait for outstanding delivery to end.
std::recursive_mutex log_gate;
USC_LogCallback logger = nullptr;

void diagnostic(const USC_Char* message) noexcept {
    static thread_local bool delivering = false;
    if (delivering) return;
    guarded([&] {
        const std::lock_guard lock(log_gate);
        if (!logger) return;
        delivering = true;
        guarded([&] { logger(message); });
        delivering = false;
    });
}
constexpr const char* instance_path = "/chromasdk";
constexpr uint32_t reactive_classes = USC_SUPPORT_KEYBOARD | USC_SUPPORT_KEYPAD | USC_SUPPORT_MOUSE;

std::string registration(const USC_AppInfo& app) {
    if (!app.supported || app.supported > USC_SUPPORT_ALL ||
        (app.category != USC_APPLICATION && app.category != USC_GAME))
        throw Error{USC_INVALID_PARAMETER};
    std::string json = R"({"title":)" + quoted(app.title, std::size(app.title), 64, true);
    json += app.category == USC_GAME ? R"(,"category":"game")" : R"(,"category":"application")";
    json += R"(,"device_supported":[)";
    for (unsigned i = 0; i < std::size(endpoints); ++i) {
        if (app.supported & (1u << i)) {
            if (json.back() != '[') json += ',';
            json += '"';
            json += endpoints[i] + 1;
            json += '"';
        }
    }
    json += R"(],"unsynapsed_editor":1,"unsynapsed_routing":1)";
    if (app.supported & reactive_classes) json += R"(,"unsynapsed_reactive":1)";
    if (app.category == USC_GAME) json += R"(,"unsynapsed_haptics":1)";
    return json + "}";
}

std::string focus() {
#ifdef UNSYNAPSED_CHROMA_TEST
    return R"({"foreground":true})";
#elif defined(_WIN32)
    const HWND window = GetForegroundWindow();
    DWORD pid = 0;
    if (!window || !GetWindowThreadProcessId(window, &pid) || !pid) return "{}";
    return pid == GetCurrentProcessId() ? R"({"foreground":true})" : R"({"foreground":false})";
#else
    return "{}";
#endif
}

// Count time spent asleep toward the server's idle expiry as well.
uint64_t uptime_ms() {
#ifdef _WIN32
    return GetTickCount64();
#else
    timespec now{};
#if defined(__APPLE__)
    constexpr auto clock_id = CLOCK_MONOTONIC;
#else
    constexpr auto clock_id = CLOCK_BOOTTIME;
#endif
    if (clock_gettime(clock_id, &now)) throw Error{USC_FAILURE};
    return static_cast<uint64_t>(now.tv_sec) * 1000 + static_cast<uint64_t>(now.tv_nsec) / 1000000;
#endif
}

} // namespace

namespace chroma {

Reply Session::exchange(const char* method, const char* path, const std::string& body, bool result_required) {
    // Never reconnect to a stale instance or replay a possibly committed
    // frame after an ambiguous transport failure. Re-init explicitly.
    const auto now = uptime_ms();
    if (lost || (last && now - last >= 15000)) {
        lost = true;
        throw Error{USC_SERVICE_NOT_ACTIVE};
    }
    lost = true;
    Reply reply(http.request(method, path, body));
    const USC_Result status = result_required || reply.has("result") ? reply.number("result") : 0;
    lost = false;
    if (status) throw Error{status};
    last = now;
    return reply;
}

void Session::open(const USC_AppInfo& app) {
    const auto body = registration(app);
    supported = app.supported;
    if (!discovery) throw Error{USC_INVALID_PARAMETER};
    http.connect(discovery);
    const auto server = exchange("GET", root, {}, false);
    if (server.text("provider") != "UnSynapsed") throw Error{USC_SERVICE_NOT_ACTIVE};
    const auto instance_info = exchange("POST", root, body, false);
    reactive = (supported & reactive_classes) && instance_info.has("unsynapsed_reactive") &&
               instance_info.number("unsynapsed_reactive") == 1;
    haptic_events = app.category == USC_GAME && instance_info.has("unsynapsed_haptics") &&
                    instance_info.number("unsynapsed_haptics") == 1;
    const auto port = instance_info.number("sessionid", 65535);
    // The local host uses the port as session ID. Verify both fields
    // and construct our own destination. Never follow a returned URL.
    const auto uri = "http://127.0.0.1:" + std::to_string(port) + instance_path;
    if (port <= 1023 || port == discovery || instance_info.text("uri") != uri)
        throw Error{USC_INVALID_DATA};
#ifdef UNSYNAPSED_CHROMA_TEST
    if (port == 54235) throw Error{USC_INVALID_DATA};
#endif
    http.connect(static_cast<uint16_t>(port));
    heartbeat();
    open_instance = true;
}

void Session::close() {
#ifdef _WIN32
    notifications.detach();
#endif
    open_instance = false;
    send("DELETE", "");
}

Reply Session::send(const char* method, const std::string& suffix, const std::string& body) {
    return exchange(method, (instance_path + suffix).c_str(), body, true);
}

void Session::heartbeat() {
    const auto reply = exchange("PUT", "/chromasdk/heartbeat", focus(), false);
    if (reply.number("tick") == 0) throw Error{USC_INVALID_DATA};
#ifdef _WIN32
    notifications.poll(*this);
#endif
}

// Older hosts do not report routes. Never guess based on the active
// clips, device count, or the unrelated numeric DEVICE_INFO_TYPE.
static uint32_t published_mask(const Reply& reply, uint32_t supported) {
    if (!reply.has("published_mask")) return 0;
    const auto mask = reply.unsigned_number("published_mask");
    if (!mask || (mask & ~supported) || (mask != supported && !std::has_single_bit(mask)))
        throw Error{USC_INVALID_DATA};
    return mask;
}

uint32_t Session::publish(const Frame& frame, USC_Guid* output) {
    const auto reply = send(output ? "POST" : "PUT", frame.endpoint, frame.json);
    if (!output) return published_mask(reply, supported);
    *output = effect_id(reply.text("id"));
    return 0;
}

void Session::draw(uint32_t device, int effect, const void* data, USC_Guid* output) {
    if (!(supported & device)) throw Error{USC_INVALID_PARAMETER};
    if (!reactive && ((device == USC_SUPPORT_KEYBOARD && effect == USC_KEYBOARD_REACTIVE) ||
                      (device == USC_SUPPORT_KEYPAD && effect == USC_KEYPAD_REACTIVE) ||
                      (device == USC_SUPPORT_MOUSE && effect == USC_MOUSE_REACTIVE)))
        throw Error{USC_NOT_SUPPORTED};
    publish(encode(device, effect, data), output);
    if (!output) player.take_over(device);
}

void Session::stored(USC_Guid id, bool remove) {
    const auto reply = send(remove ? "DELETE" : "PUT", "/effect", R"({"id":")" + guid_text(id) + R"("})");
    if (!remove) {
        const auto mask = published_mask(reply, supported);
        if (mask) player.take_over(mask);
    }
}

void Session::connected(USC_DeviceInfo* device) {
    if (!device) throw Error{USC_INVALID_PARAMETER};
    const uint32_t selector = device->type;
    // Device types 1–8 are not registration bits. Depending on the model,
    // a laptop or speaker may also be routed through Chroma Link.
    struct Type { const char* field; uint32_t routes; };
    constexpr Type types[] = {
        {"count_keyboard", USC_SUPPORT_KEYBOARD},
        {"count_mouse", USC_SUPPORT_MOUSE},
        {"count_headset", USC_SUPPORT_HEADSET},
        {"count_mousepad", USC_SUPPORT_MOUSEPAD},
        {"count_keypad", USC_SUPPORT_KEYPAD},
        {"count_system", USC_SUPPORT_KEYBOARD | USC_SUPPORT_LINK},
        {"count_speaker", USC_SUPPORT_HEADSET | USC_SUPPORT_LINK},
        {"count_link", USC_SUPPORT_LINK}
    };
    if (selector != USC_DEVICE_ALL && (selector == 0 || selector > std::size(types)))
        throw Error{USC_NOT_SUPPORTED};

    const auto status = send("GET", "/status");
    const auto available = static_cast<uint32_t>(status.number("connected_mask", USC_SUPPORT_ALL));
    if ((available & ~supported) || status.boolean("connected") != (available != 0))
        throw Error{USC_INVALID_DATA};
    if (std::none_of(std::begin(types), std::end(types), [&](Type t) { return status.has(t.field); })) {
        // Older hosts only report class presence. A keyboard or headset
        // alone cannot establish whether a system or speaker is connected.
        if (selector == USC_DEVICE_SYSTEM || selector == USC_DEVICE_SPEAKER)
            throw Error{USC_NOT_SUPPORTED};
        device->connected = selector == USC_DEVICE_ALL ? available != 0
                                                       : (available & types[selector - 1].routes) != 0;
        return;
    }

    // Require the complete set once any count is present. Check every
    // value before changing caller memory, even for a single-type query.
    uint64_t total = 0;
    uint32_t selected = 0, routes = 0;
    for (size_t i = 0; i < std::size(types); ++i) {
        const uint32_t count = status.unsigned_number(types[i].field);
        if (count) {
            if (!(available & types[i].routes)) throw Error{USC_INVALID_DATA};
            routes |= types[i].routes;
        }
        if (selector == i + 1) selected = count;
        total += count;
    }
    if ((available & ~routes) || total > UINT32_MAX || total < static_cast<uint32_t>(std::popcount(available)))
        throw Error{USC_INVALID_DATA};
    device->connected = selector == USC_DEVICE_ALL ? static_cast<uint32_t>(total) : selected;
}

} // namespace chroma

namespace {

// Keep a reference while a worker can execute code in this module. UnInit
// joins before releasing it. No waits, networking or cleanup in DllMain.
std::mutex gate;

struct ModuleRef {
#ifdef _WIN32
    HMODULE handle = nullptr;
    ModuleRef() {
        if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                                reinterpret_cast<PCWSTR>(&gate), &handle))
            throw Error{USC_FAILURE};
    }
    ~ModuleRef() { FreeLibrary(handle); }
#else
    void* handle = nullptr;
    ModuleRef() {
        Dl_info info{};
        if (dladdr(&gate, &info)) handle = dlopen(info.dli_fname, RTLD_NOLOAD | RTLD_NOW | RTLD_LOCAL);
        if (!handle) throw Error{USC_FAILURE};
    }
    ~ModuleRef() { dlclose(handle); }
#endif
};

class Worker {
    ModuleRef module;
    // Construct under initialize()'s exception guard. A standard library
    // may allocate container sentinels even for an empty player.
    Session session;
    std::binary_semaphore pending{0}, complete{0};
    std::function<void(Session&)> task;
    USC_Result outcome = 0;
    std::thread thread{[this] { run(); }};

    void run() noexcept {
        auto next = Clock::now() + 2s;
        for (;;) {
            // Check time even if the client submits frames continuously.
            if (!session.open_instance || session.lost) {
#ifdef _WIN32
                if (session.lost) session.notifications.disconnect();
#endif
                pending.acquire();
            } else if (Clock::now() >= next) {
                if (guarded([&] { session.heartbeat(); })) session.lost = true;
                next = Clock::now() + 2s;
                continue;
            } else {
                const auto due = session.player.next_frame();
                if (Clock::now() >= due) {
                    guarded([&] { session.player.advance(session); });
                    if (!pending.try_acquire()) continue;
                } else if (!pending.try_acquire_until(std::min(due, next))) {
                    continue;
                }
            }
            if (!task) break;
            outcome = guarded([&] {
                if (session.lost) throw Error{USC_SERVICE_NOT_ACTIVE};
                task(session);
            });
            complete.release();
        }
    }

public:
    // The API gate admits one submitter at a time, so there is no frame
    // backlog and callers' pointers are never used beyond the call.
    void submit(std::function<void(Session&)> request) {
        task = std::move(request);
        pending.release();
        complete.acquire();
        task = {};
        if (outcome) throw Error{outcome};
    }

    ~Worker() {
        pending.release();
        thread.join();
    }
};

Worker* client = nullptr;

template<class F>
USC_Result locked(F&& call) noexcept {
    return guarded([&] {
        const std::lock_guard lock(gate);
        call();
    });
}

USC_Result draw(uint32_t device, int effect, const void* data, USC_Guid* id) noexcept {
    return invoke([=](Session& s) { s.draw(device, effect, data, id); });
}

USC_Result initialize(const USC_AppInfo* app) noexcept {
    return locked([&] {
        if (client) throw Error{USC_ALREADY_INITIALIZED};
        if (!app) throw Error{USC_INVALID_PARAMETER};
        auto fresh = std::make_unique<Worker>();
        fresh->submit([app](Session& s) { s.open(*app); });
        client = fresh.release();
    });
}

} // namespace

void chroma::submit(std::function<void(Session&)> task) {
    const std::lock_guard lock(gate);
    if (!client) throw Error{USC_NOT_VALID_STATE};
    client->submit(std::move(task));
}

int USC_CALL PluginOpenAnimation(const USC_Char* path) {
    int id = -1;
    const auto status = locked([&] {
        if (!client) throw Error{USC_NOT_VALID_STATE};
        const std::basic_string<USC_Char> name(animation_name(path));
        client->submit([&](Session& s) { id = s.player.find(name); });
        if (id >= 0) return;

        // The API gate prevents a close or session replacement between
        // lookup and insertion. Read on this calling thread so the worker
        // can continue to send heartbeats and play other animations.
        const auto bytes = read_animation_file(name);
        client->submit([&](Session& s) { id = s.player.open(s, name, bytes); });
    });
    return status == USC_SUCCESS ? id : -1;
}

namespace {

struct EditorStatus {
    uint32_t token;
    bool open;
};

EditorStatus editor_status(Session& session) {
    const auto reply = session.send("GET", "/editor");
    const bool ready = reply.boolean("ready");
    const bool open = reply.boolean("open");
    const uint32_t token = reply.unsigned_number("token");
    if (reply.size() != 4 || ready != (token != 0) || (ready && open))
        throw Error{USC_INVALID_DATA};
    return {token, open};
}

// Keep the same session under the API gate. Query consent before touching
// the path, then read, validate and encode on the caller. The worker can
// continue playback and heartbeats between requests. No retries or paths.
int open_editor(const USC_Char* path, bool play) {
    const auto status = locked([&] {
        if (!client) throw Error{USC_NOT_VALID_STATE};
        uint32_t token = 0, supported = 0;
        client->submit([&](Session& s) {
            token = editor_status(s).token;
            if (!token) throw Error{USC_NOT_VALID_STATE};
            supported = s.supported;
        });
        const auto bytes = read_editor_file(animation_name(path), supported);
        constexpr size_t block = 256 * 1024;
        constexpr auto hex = "0123456789ABCDEF";
        for (size_t offset = 0; offset < bytes.size(); offset += block) {
            const size_t end = std::min(offset + block, bytes.size());
            std::string body = R"({"token":)" + std::to_string(token)
                + R"(,"offset":)" + std::to_string(offset) + R"(,"size":)" + std::to_string(bytes.size())
                + R"(,"play":)" + (play ? "true" : "false") + R"(,"data":")";
            body.reserve(body.size() + 2 * (end - offset) + 2);
            for (size_t i = offset; i < end; ++i) {
                body += hex[bytes[i] >> 4];
                body += hex[bytes[i] & 15];
            }
            body += R"("})";
            client->submit([&](Session& s) {
                const auto reply = s.send("PUT", "/editor", body);
                if (reply.size() != 3 || reply.unsigned_number("received") != end ||
                    reply.boolean("open") != (end == bytes.size()))
                    throw Error{USC_INVALID_DATA};
            });
        }
    });
    return status == USC_SUCCESS ? 0 : -1;
}

} // namespace

int USC_CALL PluginOpenEditorDialog(const USC_Char* path) {
    return open_editor(path, false);
}

int USC_CALL PluginOpenEditorDialogAndPlay(const USC_Char* path) {
    return open_editor(path, true);
}

bool USC_CALL PluginIsDialogOpen() {
    bool open = false;
    return invoke([&](Session& s) { open = editor_status(s).open; }) == USC_SUCCESS && open;
}

namespace {
int save(ClipRef ref, const USC_Char* name, const Canvas* create = nullptr) {
    int id = -1;
    const auto status = locked([&] {
        if (!client) throw Error{USC_NOT_VALID_STATE};
        // Reserve rollback before exposing a new name. The same API
        // gate covers the snapshot, the write and any rollback.
        std::function<void(Session&)> undo = [&](Session& s) { s.player.clips.erase(id); };
        const auto label = animation_name(name);
        Export snapshot;
        try {
            client->submit([&](Session& s) {
                if (create) {
                    if (s.player.find(label) >= 0) throw Error{USC_INVALID_PARAMETER};
                    id = s.player.create(registered(s, create->type, create->device), label);
                } else {
                    id = ref.resolve(s.player);
                }
                snapshot.capture(s.player.get(id));
            });
            snapshot.write(label);
        } catch (...) {
            if (create && id >= 0) client->submit(std::move(undo));
            throw;
        }
    });
    if (status != USC_SUCCESS) diagnostic(USC_TEXT("Could not export the animation."));
    return status == USC_SUCCESS ? id : -1;
}
} // namespace

int USC_CALL PluginCreateAnimation(const USC_Char* name, int type, int device) {
    const auto* target = chroma::canvas(type, device);
    return target ? save(-1, name, target) : -1;
}

int USC_CALL PluginSaveAnimation(int id, const USC_Char* path) {
    return save(id, path);
}

int USC_CALL PluginSaveAnimationName(const USC_Char* source, const USC_Char* path) {
    return save(source, path);
}

namespace {
void composite(const USC_Char* base, Composite::Action action, bool loop = false) {
    locked([&] {
        if (!client) throw Error{USC_NOT_VALID_STATE};
        Composite group;
        client->submit([&](Session& s) { group.select(s, animation_name(base)); });
        if (action == Composite::Action::Load || action == Composite::Action::Play) group.read();
        client->submit([&](Session& s) { group.apply(s, action, loop); });
    });
}
} // namespace

void USC_CALL PluginLoadComposite(const USC_Char* name) {
    composite(name, Composite::Action::Load);
}

void USC_CALL PluginPlayComposite(const USC_Char* name, bool loop) {
    composite(name, Composite::Action::Play, loop);
}

void USC_CALL PluginStopComposite(const USC_Char* name) {
    composite(name, Composite::Action::Stop);
}

void USC_CALL PluginUnloadComposite(const USC_Char* name) {
    composite(name, Composite::Action::Unload);
}

void USC_CALL PluginCloseComposite(const USC_Char* name) {
    composite(name, Composite::Action::Close);
}

#ifdef UNSYNAPSED_CHROMA_TEST
#ifdef _WIN32
#define TEST_EXPORT __declspec(dllexport)
#else
#define TEST_EXPORT USC_API
#endif
extern "C" TEST_EXPORT USC_Result USC_CALL SetTestPort(uint16_t port) {
    return locked([&] {
        if (client || port <= 1023 || port == 54235) throw Error{USC_INVALID_PARAMETER};
        discovery = port;
    });
}

// Observe lazy vs. eager preparation without timing guesses or changing
// the production ABI. Only this separate test library exports the probe.
extern "C" TEST_EXPORT int USC_CALL GetTestPreparedFrames(int id) {
    int count = 0;
    const auto status = invoke([&](Session& s) {
        for (const auto& frame : s.player.get(id).frames)
            if (frame.encoded) ++count;
    });
    return status == USC_SUCCESS ? count : -1;
}
#endif

void USC_CALL PluginSetLogDelegate(USC_LogCallback callback) {
    guarded([&] {
        const std::lock_guard lock(log_gate);
        logger = callback;
    });
}

USC_Result USC_CALL Init() {
    USC_AppInfo app{USC_TEXT("UnSynapsed native game"), {}, {}, USC_SUPPORT_ALL, USC_GAME};
    return InitSDK(&app);
}

USC_Result USC_CALL InitSDK(const USC_AppInfo* app) {
    const auto status = initialize(app);
    diagnostic(status == USC_SUCCESS ? USC_TEXT("Connected to UnSynapsed.")
                                     : USC_TEXT("Could not start the lighting session."));
    return status;
}

USC_Result USC_CALL UnInit() {
    const auto status = locked([] {
        if (!client) throw Error{USC_NOT_VALID_STATE};
        std::unique_ptr<Worker> owner(client);
        client = nullptr;
        owner->submit([](Session& s) { s.close(); });
    });
    diagnostic(status == USC_SUCCESS ? USC_TEXT("Closed the lighting session.")
                                     : USC_TEXT("Could not close the lighting session cleanly."));
    return status;
}

USC_Result USC_CALL IsActive(USC_Bool* active) {
    return invoke([=](Session& s) {
        if (!active) throw Error{USC_INVALID_PARAMETER};
        *active = s.send("GET", "/status").boolean("active");
    });
}

USC_Result USC_CALL IsConnected(USC_DeviceInfo* device) {
    return invoke([=](Session& s) { s.connected(device); });
}

USC_Result USC_CALL QueryDevice(USC_Guid device, USC_DeviceInfo* info) {
    return invoke([=](Session& s) {
        if (!info) throw Error{USC_INVALID_PARAMETER};
        const auto status = s.send("GET", model_endpoint(device));
        // Systems use the keyboard canvas and speakers use the headset
        // canvas. Accessories are routed through Chroma Link.
        constexpr uint32_t classes[] = {
            0, USC_SUPPORT_KEYBOARD, USC_SUPPORT_MOUSE, USC_SUPPORT_HEADSET,
            USC_SUPPORT_MOUSEPAD, USC_SUPPORT_KEYPAD, USC_SUPPORT_KEYBOARD,
            USC_SUPPORT_HEADSET, USC_SUPPORT_LINK
        };
        const uint32_t type = status.unsigned_number("type");
        if (type >= std::size(classes) || !(s.supported & classes[type]))
            throw Error{USC_INVALID_DATA};
        // Keep the entire caller buffer unchanged on an invalid reply.
        *info = USC_DeviceInfo{type, status.unsigned_number("connected")};
    });
}

void chroma::Session::event(const USC_Char* name) {
    // An empty WYVRN event clears haptics only. Older listeners never
    // accepted empty RGB labels, so only forward it after negotiation.
    if (name && !*name) {
        if (haptic_events) send("POST", "/event", R"({"name":""})");
        return;
    }
    send("POST", "/event", R"({"name":)" + quoted(name, 257, 128, false) + "}");
}

USC_Result USC_CALL SetEventName(const USC_Char* name) {
    const auto result = invoke([=](Session& s) { s.event(name); });
    // Unmatched WYVRN events are successful no-ops, including haptic-only
    // notifications. Keep the host diagnostics for the REST extension.
    return result == USC_NOT_FOUND ? USC_SUCCESS : result;
}

USC_Result USC_CALL CreateEffect(USC_Guid device, int effect, const void* data, USC_Guid* id) {
    return invoke([=](Session& s) {
        if (!s.reactive && effect == USC_GENERIC_REACTIVE) throw Error{USC_NOT_SUPPORTED};
        const auto mask = s.publish(encode(device, effect, data), id);
        if (id) return;
        if (std::memcmp(&device, &desktop, sizeof device) == 0) {
            if (mask && mask != s.supported) throw Error{USC_INVALID_DATA};
            s.player.take_over(s.supported);
        } else if (mask) {
            if (!std::has_single_bit(mask)) throw Error{USC_INVALID_DATA};
            s.player.take_over(mask);
        }
    });
}

USC_Result USC_CALL CreateKeyboardEffect(int effect, const void* data, USC_Guid* id) {
    return draw(USC_SUPPORT_KEYBOARD, effect, data, id);
}

USC_Result USC_CALL CreateMouseEffect(int effect, const void* data, USC_Guid* id) {
    return draw(USC_SUPPORT_MOUSE, effect, data, id);
}

USC_Result USC_CALL CreateHeadsetEffect(int effect, const void* data, USC_Guid* id) {
    return draw(USC_SUPPORT_HEADSET, effect, data, id);
}

USC_Result USC_CALL CreateMousepadEffect(int effect, const void* data, USC_Guid* id) {
    return draw(USC_SUPPORT_MOUSEPAD, effect, data, id);
}

USC_Result USC_CALL CreateKeypadEffect(int effect, const void* data, USC_Guid* id) {
    return draw(USC_SUPPORT_KEYPAD, effect, data, id);
}

USC_Result USC_CALL CreateChromaLinkEffect(int effect, const void* data, USC_Guid* id) {
    return draw(USC_SUPPORT_LINK, effect, data, id);
}

USC_Result USC_CALL SetEffect(USC_Guid id) {
    return invoke([=](Session& s) { s.stored(id, false); });
}

USC_Result USC_CALL DeleteEffect(USC_Guid id) {
    return invoke([=](Session& s) { s.stored(id, true); });
}

#ifndef _WIN32
static USC_Result unsupported() {
    return locked([] { throw Error{client ? USC_NOT_SUPPORTED : USC_NOT_VALID_STATE}; });
}

USC_Result USC_CALL RegisterEventNotification(USC_Window) { return unsupported(); }
USC_Result USC_CALL UnregisterEventNotification() { return unsupported(); }
#endif
