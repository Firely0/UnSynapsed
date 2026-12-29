// One explicitly selected window in the client's own process. All messages
// are asynchronous, contain two scalar values and carry no session handles.
#include "client.h"

namespace chroma {
namespace {
constexpr wchar_t property[] = L"UnSynapsedChroma.EventWindow.84EC1EA2";

DWORD owner(HWND window) noexcept {
    if (!window || window == HWND_BROADCAST || window == HWND_MESSAGE ||
        window == HWND_TOPMOST || window == HWND_NOTOPMOST || window == HWND_BOTTOM) return 0;
    DWORD process = 0;
    const DWORD thread = GetWindowThreadProcessId(window, &process);
    return process == GetCurrentProcessId() ? thread : 0;
}
} // namespace

bool Notifications::valid() const noexcept {
    // HWND values can be recycled, including on the same thread. Require
    // a property installed on this exact window for this subscription.
    return window && thread == owner(window) && GetPropW(window, property) == marker;
}

bool Notifications::post(WPARAM kind, bool state) const noexcept {
    return valid() && PostMessageW(window, USC_WM_CHROMA_EVENT, kind, state ? 1 : 0);
}

void Notifications::refresh(Session& session, bool initial) {
    const auto reply = session.send("GET", "/status");
    if (!reply.has("access") || !reply.has("enabled")) throw Error{USC_NOT_SUPPORTED};
    const bool granted = reply.boolean("access");
    const bool allowed = reply.boolean("enabled");
    const bool active = reply.boolean("active");
    const bool connected = reply.boolean("connected");
    if ((granted && (!active || !connected)) || (!allowed && (active || granted)))
        throw Error{USC_INVALID_DATA};

    if ((initial && !post(USC_EVENT_SUPPORT, true)) ||
        ((initial || access != granted) && !post(USC_EVENT_ACCESS, granted)) ||
        ((initial || enabled != allowed) && !post(USC_EVENT_ENABLED, allowed)))
        throw Error{USC_FAILURE};
    access = granted;
    enabled = allowed;
}

void Notifications::attach(Session& session, HWND target) {
    const DWORD tid = owner(target);
    if (!tid) throw Error{USC_INVALID_PARAMETER};
    if (valid() || GetPropW(target, property)) throw Error{USC_ALREADY_INITIALIZED};
    detach();

    // The worker serializes registrations. Use an opaque integer as the
    // property value, never a pointer to our code or the caller's data.
    static uintptr_t next = 0;
    if (++next == 0) ++next;
    const HANDLE token = reinterpret_cast<HANDLE>(next);
    if (owner(target) != tid || !SetPropW(target, property, token)) throw Error{USC_FAILURE};
    window = target;
    thread = tid;
    marker = token;
    try {
        refresh(session, true);
    } catch (...) {
        detach();
        throw;
    }
}

void Notifications::poll(Session& session) noexcept {
    if (!window) return;
    if (!valid()) {
        detach();
        return;
    }
    // The optional status extension must not prevent ordinary playback.
    // Leave transport loss to the worker's terminal disconnect path.
    if (guarded([&] { refresh(session, false); }) && !session.lost) detach();
}

void Notifications::disconnect() noexcept {
    if (!window) return;
    post(USC_EVENT_SUPPORT, false);
    if (access) post(USC_EVENT_ACCESS, false);
    detach();
}

void Notifications::detach() noexcept {
    if (valid()) RemovePropW(window, property);
    window = nullptr;
    thread = 0;
    marker = nullptr;
    access = enabled = false;
}
} // namespace chroma

USC_Result USC_CALL RegisterEventNotification(USC_Window window) {
    return chroma::invoke([=](chroma::Session& s) { s.notifications.attach(s, window); });
}

USC_Result USC_CALL UnregisterEventNotification() {
    return chroma::invoke([](chroma::Session& s) { s.notifications.detach(); });
}
