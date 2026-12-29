// Only the fixed loopback HTTP/1.1 dialect in engine/src/chroma/http.rs.
// No URL parsing, address resolution, redirects, proxies or ambient credentials.
#include "http.h"
#include "protocol.h"
#include <arpa/inet.h>
#include <cerrno>
#include <charconv>
#include <chrono>
#include <fcntl.h>
#include <poll.h>
#include <sys/socket.h>
#include <unistd.h>

namespace chroma {
namespace {

using Clock = std::chrono::steady_clock;
constexpr size_t max_headers = 8192;
constexpr size_t max_body = 4096;

void check(bool success) {
    if (!success) throw Error{USC_SERVICE_NOT_ACTIVE};
}

void ready(int fd, short events, Clock::time_point deadline) {
    pollfd watch{fd, events, 0};
    for (;;) {
        const auto left = std::chrono::ceil<std::chrono::milliseconds>(deadline - Clock::now()).count();
        if (left <= 0) throw Error{USC_REQUEST_ABORTED};
        const int result = poll(&watch, 1, static_cast<int>(left));
        if (result == 0) throw Error{USC_REQUEST_ABORTED};
        if (result < 0 && errno == EINTR) continue;
        check(result > 0 && (watch.revents & events));
        return;
    }
}

void open_loopback(int& fd, uint16_t port, Clock::time_point deadline) {
#ifdef __APPLE__
    fd = socket(AF_INET, SOCK_STREAM, 0);
    const int yes = 1;
    check(fd >= 0 && fcntl(fd, F_SETFD, FD_CLOEXEC) == 0 && fcntl(fd, F_SETFL, O_NONBLOCK) == 0);
    check(setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof yes) == 0);
#else
    fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    check(fd >= 0);
#endif
    sockaddr_in address{};
#ifdef __APPLE__
    address.sin_len = sizeof address;
#endif
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    address.sin_port = htons(port);
    if (::connect(fd, reinterpret_cast<sockaddr*>(&address), sizeof address) == 0) return;
    check(errno == EINPROGRESS);
    ready(fd, POLLOUT, deadline);
    int error = 0;
    socklen_t length = sizeof error;
    check(getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &length) == 0 && error == 0);
}

std::string_view line(std::string_view& input) {
    const auto end = input.find("\r\n");
    if (end == input.npos) throw Error{USC_INVALID_DATA};
    const auto value = input.substr(0, end);
    input.remove_prefix(end + 2);
    return value;
}

size_t content_size(std::string_view input, bool& close) {
    if (line(input) != "HTTP/1.1 200 OK") throw Error{USC_INVALID_DATA};
    size_t length = 0;
    while (!input.empty()) {
        std::string field(line(input));
        for (auto& c : field)
            if (c >= 'A' && c <= 'Z') c = static_cast<char>(c + ('a' - 'A'));
        const auto colon = field.find(':');
        if (!colon || colon == field.npos) throw Error{USC_INVALID_DATA};
        const auto key = std::string_view(field).substr(0, colon);
        auto value = std::string_view(field).substr(colon + 1);
        while (value.starts_with(' ') || value.starts_with('\t')) value.remove_prefix(1);
        if (key == "content-length") {
            if (length || value.empty()) throw Error{USC_INVALID_DATA};
            const char* end = value.data() + value.size();
            const auto parsed = std::from_chars(value.data(), end, length);
            if (parsed.ec != std::errc{} || parsed.ptr != end || !length || length > max_body)
                throw Error{USC_INVALID_DATA};
        } else if (key == "connection") {
            close = value != "keep-alive";
        } else if (key == "transfer-encoding" || key == "content-encoding" || key == "upgrade") {
            throw Error{USC_INVALID_DATA};
        }
    }
    if (!length) throw Error{USC_INVALID_DATA};
    return length;
}

} // namespace

void Http::reset() noexcept {
    if (socket_fd >= 0) ::close(socket_fd);
    socket_fd = -1;
}

void Http::connect(uint16_t destination) {
    reset();
    port = destination;
}

std::string Http::request(const char* method, const char* path, const std::string& body) {
    const auto deadline = Clock::now() + std::chrono::seconds(1);
    if (socket_fd < 0) open_loopback(socket_fd, port, deadline);
    std::string data = std::string(method) + " " + path + " HTTP/1.1\r\nHost: 127.0.0.1:" +
        std::to_string(port) + "\r\nContent-Type: application/json\r\nContent-Length: " +
        std::to_string(body.size()) + "\r\nConnection: keep-alive\r\n\r\n" + body;
#ifdef __APPLE__
    constexpr int flags = 0; // SO_NOSIGPIPE is set on this socket.
#else
    constexpr int flags = MSG_NOSIGNAL;
#endif
    for (size_t offset = 0; offset < data.size();) {
        ready(socket_fd, POLLOUT, deadline);
        const auto n = ::send(socket_fd, data.data() + offset, data.size() - offset, flags);
        if (n < 0 && (errno == EINTR || errno == EWOULDBLOCK || errno == EAGAIN)) continue;
        check(n > 0);
        offset += static_cast<size_t>(n);
    }
    data.clear();
    size_t header = 0, total = 0;
    bool close = false;
    while (!total || data.size() < total) {
        ready(socket_fd, POLLIN, deadline);
        char block[4096];
        const auto n = ::recv(socket_fd, block, sizeof block, 0);
        if (n < 0 && (errno == EINTR || errno == EWOULDBLOCK || errno == EAGAIN)) continue;
        check(n > 0);
        data.append(block, static_cast<size_t>(n));
        if (!header) {
            const auto end = data.find("\r\n\r\n");
            if (end == data.npos && data.size() < max_headers) continue;
            if (end == data.npos || end + 4 > max_headers) throw Error{USC_INVALID_DATA};
            header = end + 4;
            total = header + content_size(std::string_view(data).substr(0, end + 2), close);
        }
    }
    if (data.size() != total) throw Error{USC_INVALID_DATA};
    if (close) reset();
    return data.substr(header);
}

} // namespace chroma
