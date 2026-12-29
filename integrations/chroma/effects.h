#pragma once
#include "protocol.h"
#include <string>

namespace chroma {

inline constexpr USC_Guid desktop{0xeb96ab11, 0xe327, 0x4bc0, {0xb3, 0xe3, 0x86, 0x2b, 0xbb, 0x96, 0x3b, 0x5d}};

inline constexpr const char* endpoints[]{
    "/keyboard", "/mouse", "/headset", "/mousepad", "/keypad", "/chromalink"
};

struct Frame {
    std::string endpoint;
    std::string json;
};

std::string model_endpoint(USC_Guid model);
Frame encode(uint32_t device, int effect, const void* data);
Frame encode(USC_Guid model, int effect, const void* data);

} // namespace chroma
