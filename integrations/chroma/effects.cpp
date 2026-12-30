// Translate SDK effects into validated host operations. Sending partial
// changes as a separate effect keeps older hosts from painting a whole
// mouse with one LED's color. See the ABI references in README.md.
#include "effects.h"
#include <charconv>
#include <cstring>
#include <iterator>

namespace chroma {
namespace {

// ABI callers may use other, layout-compatible types. Copy bytes instead
// of dereferencing an aliased struct or retaining the caller's pointer.
template<class T>
T read(const void* data, size_t offset = 0) {
    if (!data) throw Error{USC_INVALID_PARAMETER};
    T value;
    std::memcpy(&value, static_cast<const uint8_t*>(data) + offset, sizeof value);
    return value;
}

void check_color(uint32_t value, bool key) {
    const uint32_t high = value >> 24;
    if (high && !(key && (high == 1 || high == 0xff))) throw Error{USC_INVALID_PARAMETER};
}

std::string solid(uint32_t color) {
    check_color(color, false);
    return R"({"effect":"CHROMA_STATIC","param":{"color":)" + std::to_string(color) + "}}";
}

std::string pixels(const void* data, size_t rows, size_t cols, size_t offset = 0, bool keys = false) {
    std::string out = "[";
    out.reserve(rows * (cols * 11 + 3) + 2);
    for (size_t r = 0; r < rows; ++r) {
        if (r) out += ',';
        if (rows > 1) out += '[';
        for (size_t c = 0; c < cols; ++c) {
            const uint32_t color = read<uint32_t>(data, offset);
            check_color(color, keys);
            offset += sizeof(uint32_t);
            if (c) out += ',';
            char digits[10]; // UINT32_MAX
            const auto end = std::to_chars(digits, digits + sizeof digits, color).ptr;
            out.append(digits, end);
        }
        if (rows > 1) out += ']';
    }
    out += ']';
    return out;
}

std::string custom(const void* data, size_t rows, size_t cols, bool v2 = false, size_t offset = 0) {
    return std::string(v2 ? R"({"effect":"CHROMA_CUSTOM2","param":)" : R"({"effect":"CHROMA_CUSTOM","param":)")
        + pixels(data, rows, cols, offset) + "}";
}

std::string keyboard_keys(const void* data, bool extended) {
    const size_t rows = extended ? 8 : 6;
    const size_t cols = extended ? 24 : 22;
    std::string out = extended ? R"({"effect":"CHROMA_CUSTOM2")" : R"({"effect":"CHROMA_CUSTOM_KEY")";
    out += R"(,"param":{"color":)" + pixels(data, rows, cols);
    // Both layouts use the same 6 x 22 key plane.
    out += R"(,"key":)" + pixels(data, 6, 22, rows * cols * sizeof(uint32_t), true) + "}}";
    return out;
}

constexpr char none[] = R"({"effect":"CHROMA_NONE"})";
constexpr char spectrum[] = R"({"effect":"CHROMA_SPECTRUMCYCLING"})";

std::string mouse_led(uint32_t led, const std::string& value) {
    if (led == USC_MOUSE_ALL_LEDS) return value;
    if (led < USC_MOUSE_WHEEL || led > USC_MOUSE_RIGHT_7) throw Error{USC_NOT_SUPPORTED};
    return R"({"effect":"USC_MOUSE_LED","param":{"led":)" + std::to_string(led)
        + R"(,"value":)" + value + "}}";
}

std::string wave(const void* data, bool mouse = false) {
    const uint32_t direction = read<uint32_t>(data);
    if (mouse ? direction > USC_MOUSE_BACK_TO_FRONT :
                (direction != USC_LEFT_TO_RIGHT && direction != USC_RIGHT_TO_LEFT))
        throw Error{USC_INVALID_PARAMETER};
    return R"({"effect":"CHROMA_WAVE","param":{"direction":)"
        + std::to_string(mouse ? direction + 1 : direction) + "}}";
}

std::string one_color(uint32_t color, bool blink = false) {
    check_color(color, false);
    const char* name = blink ? "CHROMA_BLINKING" : "CHROMA_BREATHING";
    return std::string(R"({"effect":")") + name + R"(","param":{"color":)" + std::to_string(color) + "}}";
}

std::string reactive(const void* data, size_t offset = 0) {
    const auto value = read<USC_Reactive>(data, offset);
    if (value.duration < USC_DURATION_SHORT || value.duration > USC_DURATION_LONG)
        throw Error{USC_INVALID_PARAMETER};
    check_color(value.color, false);
    return R"({"effect":"CHROMA_REACTIVE","param":{"duration":)" + std::to_string(value.duration)
        + R"(,"color":)" + std::to_string(value.color) + "}}";
}

// Mouse has an extra LED selector and a single-color mode. Read only
// populated fields, particularly when callers choose random colors.
std::string breathing(const void* data, bool mouse = false) {
    const size_t offset = mouse ? sizeof(uint32_t) : 0;
    const auto type = read<uint32_t>(data, offset);
    if (type == (mouse ? 3u : 2u)) return R"({"effect":"CHROMA_BREATHING","param":{"type":2}})";
    if (!type || type > (mouse ? 2u : 1u)) throw Error{USC_INVALID_PARAMETER};
    const auto first = read<uint32_t>(data, offset + sizeof(uint32_t));
    if (mouse && type == 1) return one_color(first);
    const auto second = read<uint32_t>(data, offset + 2 * sizeof(uint32_t));
    check_color(first, false);
    check_color(second, false);
    return R"({"effect":"CHROMA_BREATHING","param":{"type":1,"color1":)" + std::to_string(first)
        + R"(,"color2":)" + std::to_string(second) + "}}";
}

std::string by_class(uint32_t device, int effect, const void* data) {
    if (effect == USC_NONE) {
        if (device == USC_SUPPORT_MOUSE && data) return mouse_led(read<uint32_t>(data), none);
        return none;
    }
    switch (device) {
    case USC_SUPPORT_KEYBOARD:
        if (effect == USC_KEYBOARD_REACTIVE) return reactive(data);
        if (effect == USC_KEYBOARD_SPECTRUMCYCLING) return spectrum;
        if (effect == USC_KEYBOARD_BREATHING) return breathing(data);
        if (effect == USC_KEYBOARD_WAVE) return wave(data);
        if (effect == USC_KEYBOARD_STATIC) return solid(read<uint32_t>(data));
        if (effect == USC_KEYBOARD_CUSTOM) return custom(data, 6, 22);
        if (effect == USC_KEYBOARD_CUSTOM_KEY) return keyboard_keys(data, false);
        if (effect == USC_KEYBOARD_CUSTOM2) return keyboard_keys(data, true);
        break;
    case USC_SUPPORT_MOUSE:
        if (effect == USC_MOUSE_REACTIVE)
            return mouse_led(read<uint32_t>(data), reactive(data, offsetof(USC_MouseReactive, duration)));
        if (effect == USC_MOUSE_STATIC || effect == USC_MOUSE_BLINKING) {
            const auto mouse = read<USC_MouseStatic>(data);
            return mouse_led(mouse.led, effect == USC_MOUSE_STATIC ? solid(mouse.color) : one_color(mouse.color, true));
        }
        if (effect == USC_MOUSE_SPECTRUMCYCLING)
            return data ? mouse_led(read<uint32_t>(data), spectrum) : spectrum;
        if (effect == USC_MOUSE_WAVE) return wave(data, true);
        if (effect == USC_MOUSE_BREATHING)
            return mouse_led(read<uint32_t>(data), breathing(data, true));
        if (effect == USC_MOUSE_STATIC2) return solid(read<uint32_t>(data));
        if (effect == USC_MOUSE_CUSTOM) return custom(data, 1, 30);
        if (effect == USC_MOUSE_CUSTOM2) return custom(data, 9, 7, true);
        break;
    case USC_SUPPORT_HEADSET:
        if (effect == USC_HEADSET_SPECTRUMCYCLING) return spectrum;
        if (effect == USC_HEADSET_BREATHING) return one_color(read<uint32_t>(data));
        if (effect == USC_HEADSET_STATIC) return solid(read<uint32_t>(data));
        if (effect == USC_HEADSET_CUSTOM) return custom(data, 1, 5);
        break;
    case USC_SUPPORT_MOUSEPAD:
        if (effect == USC_MOUSEPAD_SPECTRUMCYCLING) return spectrum;
        if (effect == USC_MOUSEPAD_BREATHING) return breathing(data);
        if (effect == USC_MOUSEPAD_WAVE) return wave(data);
        if (effect == USC_MOUSEPAD_STATIC) return solid(read<uint32_t>(data));
        if (effect == USC_MOUSEPAD_CUSTOM) return custom(data, 1, 15);
        if (effect == USC_MOUSEPAD_CUSTOM2) return custom(data, 1, 20, true);
        break;
    case USC_SUPPORT_KEYPAD:
        if (effect == USC_KEYPAD_REACTIVE) return reactive(data);
        if (effect == USC_KEYPAD_SPECTRUMCYCLING) return spectrum;
        if (effect == USC_KEYPAD_BREATHING) return breathing(data);
        if (effect == USC_KEYPAD_WAVE) return wave(data);
        if (effect == USC_KEYPAD_STATIC) return solid(read<uint32_t>(data));
        if (effect == USC_KEYPAD_CUSTOM) return custom(data, 4, 5);
        break;
    case USC_SUPPORT_LINK:
        if (effect == USC_LINK_STATIC) return solid(read<uint32_t>(data));
        if (effect == USC_LINK_CUSTOM) return custom(data, 1, 5);
        break;
    }
    throw Error{USC_NOT_SUPPORTED};
}

template<class T>
void check_header(const void* data) {
    if (read<size_t>(data) != sizeof(T)) throw Error{USC_INVALID_PARAMETER};
    if (read<uint32_t>(data, offsetof(T, param))) throw Error{USC_NOT_SUPPORTED};
}

std::string by_model(USC_Guid model, int effect, const void* data) {
    if (effect == USC_NONE) return none;
    if (effect == USC_GENERIC_REACTIVE) {
        if (std::memcmp(&model, &desktop, sizeof model) == 0) throw Error{USC_NOT_SUPPORTED};
        check_header<USC_GenericReactive>(data);
        return reactive(data, offsetof(USC_GenericReactive, duration));
    }
    if (effect == USC_GENERIC_STATIC) {
        if (std::memcmp(&model, &desktop, sizeof model) == 0) return solid(read<uint32_t>(data));
        check_header<USC_GenericStatic>(data);
        return solid(read<uint32_t>(data, offsetof(USC_GenericStatic, color)));
    }
    if (effect == USC_GENERIC_CUSTOM) {
        if (std::memcmp(&model, &desktop, sizeof model) == 0) return custom(data, 19, 37);
        check_header<USC_GenericCustom>(data);
        return custom(data, 30, 30, false, offsetof(USC_GenericCustom, color));
    }
    throw Error{USC_NOT_SUPPORTED};
}

} // namespace

Frame encode(uint32_t device, int effect, const void* data) {
    for (unsigned i = 0; i < std::size(endpoints); ++i) {
        if (device == (1u << i)) return {endpoints[i], by_class(device, effect, data)};
    }
    throw Error{USC_INVALID_PARAMETER};
}

std::string model_endpoint(USC_Guid model) {
    return "/devid=" + guid_text(model);
}

Frame encode(USC_Guid model, int effect, const void* data) {
    return {model_endpoint(model), by_model(model, effect, data)};
}

} // namespace chroma
