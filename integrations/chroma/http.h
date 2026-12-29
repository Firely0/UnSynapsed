#pragma once
#include <cstdint>
#ifdef _WIN32
#include <windows.h>
#include <winhttp.h>
#endif
#include <memory>
#include <string>

namespace chroma {

class Http {
#ifdef _WIN32
    struct Close {
        void operator()(HINTERNET h) const noexcept { WinHttpCloseHandle(h); }
    };
    using Handle = std::unique_ptr<void, Close>;
    Handle session;
    Handle connection;
#else
    int socket_fd = -1;
    uint16_t port = 0;
    void reset() noexcept;
#endif

public:
    Http() = default;
    Http(const Http&) = delete;
    Http& operator=(const Http&) = delete;
#ifndef _WIN32
    ~Http() { reset(); }
#endif
    void connect(uint16_t port);
    std::string request(const char* method, const char* path, const std::string& body);
};

} // namespace chroma
