#pragma once

#include <algorithm>

namespace chroma::color {

// Packed BGR with red in the low byte. Saturate before packing so an
// overflowing channel never carries into its neighbor or the key flag.
constexpr int red(int value) { return value & 255; }
constexpr int green(int value) { return (value >> 8) & 255; }
constexpr int blue(int value) { return (value >> 16) & 255; }

constexpr int pack(int r, int g, int b) {
    return std::clamp(r, 0, 255)
        | (std::clamp(g, 0, 255) << 8)
        | (std::clamp(b, 0, 255) << 16);
}

constexpr int add(int target, int source) {
    return pack(red(target) + red(source), green(target) + green(source), blue(target) + blue(source));
}

constexpr int subtract(int target, int source) {
    return pack(red(target) - red(source), green(target) - green(source), blue(target) - blue(source));
}

} // namespace chroma::color
