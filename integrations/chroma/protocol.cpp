#include "protocol.h"
#include <charconv>
#include <cstring>

namespace chroma {
namespace {

void hex(std::string& out, uint32_t value, unsigned digits) {
    while (digits) out += "0123456789ABCDEF"[(value >> (4 * --digits)) & 15];
}

uint32_t integer(std::string_view text, int base) {
    uint32_t value = 0;
    const char* end = text.data() + text.size();
    const auto result = std::from_chars(text.data(), end, value, base);
    if (result.ec != std::errc{} || result.ptr != end) throw Error{USC_INVALID_DATA};
    return value;
}

void space(std::string_view& input) {
    const auto offset = input.find_first_not_of(" \t\r\n");
    input.remove_prefix(offset == input.npos ? input.size() : offset);
}

void expect(std::string_view& input, char token) {
    space(input);
    if (input.empty() || input.front() != token) throw Error{USC_INVALID_DATA};
    input.remove_prefix(1);
}

// The server only returns literal ASCII field names, provider, version,
// GUIDs and a loopback URI. Reject escapes rather than decode URL aliases.
std::string_view literal(std::string_view& input) {
    expect(input, '"');
    const auto end = input.find('"');
    if (end == input.npos) throw Error{USC_INVALID_DATA};
    const auto value = input.substr(0, end);
    for (char raw : value) {
        const auto c = static_cast<unsigned char>(raw);
        if (c < 0x20 || c > 0x7e || c == '\\') throw Error{USC_INVALID_DATA};
    }
    input.remove_prefix(end + 1);
    return value;
}

} // namespace

// The SDK title buffer can exceed the host's 64-scalar display limit.
// Truncate titles at a scalar boundary. Never truncate event identifiers.
Text checked_text(const USC_Char* text, size_t capacity, size_t limit, bool truncate) {
    if (!text || !*text) throw Error{USC_INVALID_PARAMETER};
    size_t count = 0, length = 0;
    for (size_t i = 0; i < capacity; ++i) {
        const uint16_t c = text[i];
        if (!c) return {text, length};
        if (c < 0x20 || (c >= 0x7f && c < 0xa0) || (c >= 0xdc00 && c < 0xe000))
            throw Error{USC_INVALID_PARAMETER};
        if (c >= 0xd800 && c < 0xdc00 &&
            (++i == capacity || text[i] < 0xdc00 || text[i] >= 0xe000))
            throw Error{USC_INVALID_PARAMETER};
        if (++count > limit) {
            if (!truncate) throw Error{USC_INVALID_PARAMETER};
            continue;
        }
        length = i + 1;
    }
    throw Error{USC_INVALID_PARAMETER};
}

std::string quoted(const USC_Char* text, size_t capacity, size_t limit, bool truncate) {
    std::string out = "\"";
    for (USC_Char unit : checked_text(text, capacity, limit, truncate)) {
        out += "\\u";
        hex(out, unit, 4);
    }
    return out + '"';
}

std::string guid_text(USC_Guid id) {
    std::string out;
    out.reserve(36);
    hex(out, id.Data1, 8);
    out += '-';
    hex(out, id.Data2, 4);
    out += '-';
    hex(out, id.Data3, 4);
    for (size_t i = 0; i < 8; ++i) {
        if (i == 0 || i == 2) out += '-';
        hex(out, id.Data4[i], 2);
    }
    return out;
}

USC_Guid effect_id(std::string_view text) {
    if (text.size() != 36 || text[8] != '-' || text[13] != '-' || text[18] != '-' || text[23] != '-')
        throw Error{USC_INVALID_DATA};
    USC_Guid id{};
    id.Data1 = integer(text.substr(0, 8), 16);
    id.Data2 = static_cast<uint16_t>(integer(text.substr(9, 4), 16));
    id.Data3 = static_cast<uint16_t>(integer(text.substr(14, 4), 16));
    for (size_t i = 0; i < 8; ++i)
        id.Data4[i] = static_cast<uint8_t>(integer(text.substr((i < 2 ? 19 : 20) + i * 2, 2), 16));
    const USC_Guid zero{};
    if (!std::memcmp(&id, &zero, sizeof id)) throw Error{USC_INVALID_DATA};
    return id;
}

Reply::Reply(std::string_view input) {
    expect(input, '{');
    for (;;) {
        const auto key = literal(input);
        expect(input, ':');
        space(input);
        const auto start = input;
        if (input.starts_with('"')) {
            literal(input);
        } else if (input.starts_with("true")) {
            input.remove_prefix(4);
        } else if (input.starts_with("false")) {
            input.remove_prefix(5);
        } else {
            const auto n = input.find_first_not_of("0123456789");
            if (n == 0 || n == input.npos || (n > 1 && input.front() == '0')) throw Error{USC_INVALID_DATA};
            input.remove_prefix(n);
        }
        const auto value = start.substr(0, start.size() - input.size());
        if (fields.size() == 16 || !fields.emplace(key, value).second) throw Error{USC_INVALID_DATA};
        space(input);
        if (input.starts_with('}')) break;
        expect(input, ',');
    }
    input.remove_prefix(1);
    space(input);
    if (!input.empty()) throw Error{USC_INVALID_DATA};
}

std::string_view Reply::get(std::string_view key) const {
    const auto field = fields.find(key);
    if (field == fields.end()) throw Error{USC_INVALID_DATA};
    return field->second;
}

std::string_view Reply::text(std::string_view key) const {
    const auto value = get(key);
    if (!value.starts_with('"')) throw Error{USC_INVALID_DATA};
    return value.substr(1, value.size() - 2);
}

bool Reply::boolean(std::string_view key) const {
    const auto value = get(key);
    if (value == "true") return true;
    if (value == "false") return false;
    throw Error{USC_INVALID_DATA};
}

uint32_t Reply::unsigned_number(std::string_view key) const {
    return integer(get(key), 10);
}

USC_Result Reply::number(std::string_view key, USC_Result max) const {
    const uint32_t value = unsigned_number(key);
    if (value > static_cast<uint32_t>(max)) throw Error{USC_INVALID_DATA};
    return static_cast<USC_Result>(value);
}

} // namespace chroma
