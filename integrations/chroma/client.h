#pragma once
#include "animation.h"
#include "http.h"
#include <functional>
#include <new>
#include <utility>

namespace chroma {

#ifdef _WIN32
class Notifications {
    HWND window = nullptr;
    DWORD thread = 0;
    HANDLE marker = nullptr;
    bool access = false, enabled = false;

    bool valid() const noexcept;
    bool post(WPARAM kind, bool state) const noexcept;
    void refresh(Session& session, bool initial);

public:
    ~Notifications() { detach(); }
    void attach(Session& session, HWND target);
    void poll(Session& session) noexcept;
    void disconnect() noexcept;
    void detach() noexcept;
};
#endif

// Only the worker accesses these fields. The registration, stored IDs and
// animation player all expire together.
class Session {
    Http http;
    uint64_t last = 0;
    Reply exchange(const char* method, const char* path, const std::string& body, bool result_required);

public:
    Player player;
#ifdef _WIN32
    Notifications notifications;
#endif
    uint32_t supported = 0;
    bool lost = false;
    bool open_instance = false;
    bool forward_events = false;
    bool haptic_events = false;
    bool reactive = false;

    void open(const USC_AppInfo& app);
    void close();
    Reply send(const char* method, const std::string& suffix, const std::string& body = {});
    void heartbeat();
    void event(const USC_Char* name);
    uint32_t publish(const Frame& frame, USC_Guid* output = nullptr);
    void draw(uint32_t device, int effect, const void* data, USC_Guid* output);
    void stored(USC_Guid id, bool remove);
    void connected(USC_DeviceInfo* device);
};

template<class F>
USC_Result guarded(F&& call) noexcept {
    try {
        call();
        return USC_SUCCESS;
    } catch (const Error& e) {
        return e.code;
    } catch (const std::bad_alloc&) {
        return USC_NOT_ENOUGH_MEMORY;
    } catch (...) {
        return USC_FAILURE;
    }
}

// Construct the task within the exception boundary too. Its captured
// buffers stay valid until the worker has completed it.
void submit(std::function<void(Session&)> task);

template<class F>
USC_Result invoke(F&& call) noexcept {
    return guarded([&] { submit(std::forward<F>(call)); });
}

} // namespace chroma
