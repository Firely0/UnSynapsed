#pragma once
#include "UnSynapsedChroma.h"
#include <map>
#include <string>
#include <string_view>

namespace chroma {

struct Error {
    USC_Result code;
};

using Text = std::basic_string_view<USC_Char>;
Text checked_text(const USC_Char* text, size_t capacity, size_t limit, bool truncate);
std::string quoted(const USC_Char* text, size_t capacity, size_t limit, bool truncate);
std::string guid_text(USC_Guid id);
USC_Guid effect_id(std::string_view text);

// Only the host's bounded, flat success/error objects are accepted. No
// untrusted JSON string is ever interpolated into a request path or body.
class Reply {
    std::map<std::string, std::string, std::less<>> fields;
    std::string_view get(std::string_view key) const;

public:
    explicit Reply(std::string_view input);
    size_t size() const { return fields.size(); }
    bool has(std::string_view key) const { return fields.find(key) != fields.end(); }
    std::string_view text(std::string_view key) const;
    bool boolean(std::string_view key) const;
    uint32_t unsigned_number(std::string_view key) const;
    USC_Result number(std::string_view key, USC_Result max = INT32_MAX) const;
};

} // namespace chroma
