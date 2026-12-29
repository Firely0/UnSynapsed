// Synchronous loopback transport. All handles belong to the client worker.
#include "http.h"
#include "protocol.h"
#include <cstring>

namespace chroma {
namespace {

constexpr DWORD timeout_ms = 1000;
constexpr DWORD max_reply = 4096;

void check(bool success) {
    if (!success) {
        const bool timeout = GetLastError() == ERROR_WINHTTP_TIMEOUT;
        throw Error{timeout ? ERROR_REQUEST_ABORTED : ERROR_SERVICE_NOT_ACTIVE};
    }
}

void option(HINTERNET h, DWORD name, DWORD value) {
    check(WinHttpSetOption(h, name, &value, sizeof value) != FALSE);
}

DWORD number_header(HINTERNET h, DWORD header) {
    DWORD value = 0, size = sizeof value;
    if (!WinHttpQueryHeaders(h, header | WINHTTP_QUERY_FLAG_NUMBER, nullptr, &value, &size, nullptr))
        throw Error{ERROR_INVALID_DATA};
    return value;
}

} // namespace

void Http::connect(uint16_t port) {
    if (!session) {
        session.reset(WinHttpOpen(L"UnSynapsedChroma", WINHTTP_ACCESS_TYPE_NO_PROXY,
                                  WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0));
        check(session != nullptr);
        check(WinHttpSetTimeouts(session.get(), timeout_ms, timeout_ms, timeout_ms, timeout_ms) != FALSE);
        option(session.get(), WINHTTP_OPTION_CONNECT_RETRIES, 1);
    }
    connection.reset(WinHttpConnect(session.get(), L"127.0.0.1", port, 0));
    check(connection != nullptr);
}

std::string Http::request(const char* method, const char* path, const std::string& body) {
    const std::wstring verb(method, method + std::strlen(method));
    const std::wstring target(path, path + std::strlen(path));
    Handle req(WinHttpOpenRequest(connection.get(), verb.c_str(), target.c_str(), nullptr, WINHTTP_NO_REFERER,
                                  WINHTTP_DEFAULT_ACCEPT_TYPES, 0));
    check(req != nullptr);
    option(req.get(), WINHTTP_OPTION_DISABLE_FEATURE,
           WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION);
    option(req.get(), WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, timeout_ms);
    option(req.get(), WINHTTP_OPTION_MAX_RESPONSE_HEADER_SIZE, 8192);
    const DWORD length = static_cast<DWORD>(body.size());
    const auto start = GetTickCount64();
    check(WinHttpSendRequest(req.get(), L"Content-Type: application/json\r\n", DWORD(-1),
                             length ? const_cast<char*>(body.data()) : nullptr, length, length, 0) != FALSE);
    check(WinHttpReceiveResponse(req.get(), nullptr) != FALSE);
    if (number_header(req.get(), WINHTTP_QUERY_STATUS_CODE) != HTTP_STATUS_OK)
        throw Error{ERROR_INVALID_DATA};

    // UnSynapsed always frames these small JSON objects with Content-Length.
    // Cap the aggregate time as well as individual reads for trickling replies.
    const DWORD expected = number_header(req.get(), WINHTTP_QUERY_CONTENT_LENGTH);
    if (expected == 0 || expected > max_reply) throw Error{ERROR_INVALID_DATA};
    std::string reply(expected, '\0');
    for (DWORD offset = 0; offset < expected;) {
        if (GetTickCount64() - start >= 2 * timeout_ms) throw Error{ERROR_REQUEST_ABORTED};
        DWORD count = 0;
        check(WinHttpReadData(req.get(), reply.data() + offset, expected - offset, &count) != FALSE);
        if (count == 0) throw Error{ERROR_INVALID_DATA};
        offset += count;
    }
    return reply;
}

} // namespace chroma
