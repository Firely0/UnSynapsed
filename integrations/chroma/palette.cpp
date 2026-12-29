// Color-only edits share the existing clip worker. An indexed and a
// named call resolve the clip and validate its frame under the same gate.
#include "client.h"
#include "palette.h"

#include <cmath>
#include <random>

namespace {
using namespace chroma;
using namespace chroma::color;
using Index = std::optional<int>;

bool channel(int n) { return 0 <= n && n <= 255; }
bool unit(float n) { return std::isfinite(n) && n >= 0 && n <= 1; }

int blend(int a, int b, double amount) {
    const auto component = [=](int x, int y) {
        return static_cast<int>(std::lerp(static_cast<double>(x), static_cast<double>(y), amount));
    };
    return pack(component(red(a), red(b)), component(green(a), green(b)), component(blue(a), blue(b)));
}

int tint(int c, int scale) {
    return pack(red(c) * red(scale) / 255, green(c) * green(scale) / 255, blue(c) * blue(scale) / 255);
}

template<class F>
void paint(ClipRef ref, Index at, F transform) {
    invoke([=](Session& session) {
        auto& clip = ref.get(session.player);
        if (at) clip.at(*at);
        const size_t start = at ? static_cast<size_t>(*at) : 0;
        const size_t end = at ? start + 1 : clip.frames.size();
        const size_t length = static_cast<size_t>(clip.target.count());
        for (size_t i = start; i < end; ++i) {
            auto& sample = clip.frames[i];
            for (size_t p = 0; p < length; ++p)
                sample.colors[p] = transform(sample.colors[p], i, clip.frames.size());
            if (clip.target.keyboard()) {
                for (int& key : sample.keys)
                    if (key & key_flag)
                        key = (key & ~0xffffff) | transform(key & 0xffffff, i, clip.frames.size());
            }
            sample.encoded.reset();
        }
    });
}

template<class F>
void pixels(ClipRef ref, Index at, F transform) {
    paint(ref, at, [=](int c, size_t, size_t) { return transform(c); });
}

void masked(ClipRef ref, Index at, bool lit, int value) {
    if (rgb(value))
        pixels(ref, at, [=](int c) { return (c != 0) == lit ? value : c; });
}

void offset_rgb(ClipRef ref, Index at, bool skip_dark, int dr, int dg, int db) {
    // Even INT_MIN/MAX have a defined, saturated result.
    const int r = std::clamp(dr, -255, 255);
    const int g = std::clamp(dg, -255, 255);
    const int b = std::clamp(db, -255, 255);
    pixels(ref, at, [=](int c) {
        return skip_dark && !c ? 0 : pack(red(c) + r, green(c) + g, blue(c) + b);
    });
}

void gain(ClipRef ref, Index at, float value) {
    if (!std::isfinite(value) || value < 0 || value > 255) return;
    pixels(ref, at, [=](int c) {
        return pack(static_cast<int>(red(c) * value), static_cast<int>(green(c) * value),
                    static_cast<int>(blue(c) * value));
    });
}

void color_gain(ClipRef ref, Index at, int value) {
    if (rgb(value)) pixels(ref, at, [=](int c) { return tint(c, value); });
}

void channel_copy(ClipRef ref, int source, float first, float second) {
    if (!unit(first) || !unit(second)) return;
    pixels(ref, std::nullopt, [=](int c) {
        const int original = (c >> source) & 255;
        const int a = static_cast<int>(original * first);
        const int b = static_cast<int>(original * second);
        if (source == 0) return pack(original, a, b);
        return source == 8 ? pack(a, original, b) : pack(a, b, original);
    });
}

void gradient(ClipRef ref, int a, int b) {
    if (!rgb(a) || !rgb(b)) return;
    paint(ref, std::nullopt, [=](int c, size_t index, size_t count) {
        return tint(c, blend(a, b, static_cast<double>(index + 1) / static_cast<double>(count)));
    });
}

void colorize(ClipRef ref, Index at, bool skip_dark, int a, int b) {
    if (!rgb(a) || !rgb(b)) return;
    pixels(ref, at, [=](int c) {
        if (skip_dark && !c) return 0;
        return blend(a, b, (red(c) + green(c) + blue(c)) / 765.0);
    });
}

// A threshold compares individual RGB components, never the ordering
// of packed integers. The two-sided operation leaves the middle intact.
void fill_threshold(ClipRef ref, Index at, int r, int g, int b, int value) {
    if (!channel(r) || !channel(g) || !channel(b) || !rgb(value)) return;
    pixels(ref, at, [=](int c) {
        return red(c) <= r && green(c) <= g && blue(c) <= b ? value : c;
    });
}

void range(ClipRef ref, Index at, bool subtractive, int low, int bottom, int high, int top) {
    if (!channel(low) || !channel(high) || low > high || !rgb(bottom) || !rgb(top)) return;
    pixels(ref, at, [=](int c) {
        if (red(c) <= low && green(c) <= low && blue(c) <= low)
            return subtractive ? subtract(c, bottom) : bottom;
        if (red(c) >= high && green(c) >= high && blue(c) >= high)
            return subtractive ? subtract(c, top) : top;
        return c;
    });
}

// Runs only on the clip worker. Keep this animation noise generator
// independent of a game's random-number state.
int noise(bool grayscale) {
    thread_local std::mt19937 generator(static_cast<unsigned>(Clock::now().time_since_epoch().count()));
    const int value = static_cast<int>(generator() & 0xffffffu);
    return grayscale ? red(value) * 0x010101 : value;
}

void random_frames(ClipRef ref, int count, float seconds, bool grayscale) {
    if (count < 1 || static_cast<size_t>(count) > max_frames) return;
    invoke([=](Session& session) {
        auto& clip = ref.get(session.player);
        check_duration(seconds);
        session.player.check_capacity(static_cast<size_t>(count), &clip);
        std::deque<Sample> frames(static_cast<size_t>(count));
        for (auto& sample : frames) {
            sample.seconds = seconds;
            std::fill_n(sample.colors.begin(), clip.target.count(), noise(grayscale));
        }
        clip.replace_frames(std::move(frames));
    });
}

void custom_mode(ClipRef ref, bool enabled) {
    invoke([=](Session& session) {
        auto& clip = ref.get(session.player);
        if (!clip.target.keyboard()) return;
        for (auto& sample : clip.frames) {
            for (size_t i = 0; i < sample.keys.size(); ++i) {
                if (enabled) {
                    sample.keys[i] = key_flag | sample.key_color(clip.target, i);
                } else if (sample.keys[i] & key_flag) {
                    // Bake the current override into its grid cell. The
                    // one-cell border on extended keyboards is untouched.
                    sample.colors[clip.target.key_pixel(i)] = sample.keys[i] & 0xffffff;
                    sample.keys[i] = 0;
                }
            }
            sample.encoded.reset();
        }
    });
}

} // namespace

int USC_CALL PluginAddColor(int a, int b) {
    return rgb(a) && rgb(b) ? add(a, b) : -1;
}

int USC_CALL PluginSubtractColor(int a, int b) {
    return rgb(a) && rgb(b) ? subtract(a, b) : -1;
}

float USC_CALL PluginLerp(float start, float end, float amount) {
    if (!std::isfinite(start) || !std::isfinite(end) || !unit(amount)) return 0;
    return std::lerp(start, end, amount);
}

int USC_CALL PluginLerpColor(int from, int to, float amount) {
    return rgb(from) && rgb(to) && unit(amount) ? blend(from, to, amount) : -1;
}

USC_Result USC_CALL PluginSetCustomColorFlag2D(int device, int* colors) {
    if (!colors || device != USC_2D_KEYBOARD) return USC_INVALID_PARAMETER;
    for (int i = 0; i < key_plane; ++i)
        if (!rgb(colors[i] & ~key_flag)) return USC_INVALID_PARAMETER;
    for (int i = 0; i < key_plane; ++i) colors[i] |= key_flag;
    return USC_SUCCESS;
}

void USC_CALL PluginCopyBlueChannelAllFrames(int id, float redIntensity, float greenIntensity) {
    channel_copy(id, 16, redIntensity, greenIntensity);
}

void USC_CALL PluginCopyBlueChannelAllFramesName(const USC_Char* name, float redIntensity, float greenIntensity) {
    channel_copy(name, 16, redIntensity, greenIntensity);
}

void USC_CALL PluginCopyGreenChannelAllFrames(int id, float redIntensity, float blueIntensity) {
    channel_copy(id, 8, redIntensity, blueIntensity);
}

void USC_CALL PluginCopyGreenChannelAllFramesName(const USC_Char* name, float redIntensity, float blueIntensity) {
    channel_copy(name, 8, redIntensity, blueIntensity);
}

void USC_CALL PluginCopyRedChannelAllFrames(int id, float greenIntensity, float blueIntensity) {
    channel_copy(id, 0, greenIntensity, blueIntensity);
}

void USC_CALL PluginCopyRedChannelAllFramesName(const USC_Char* name, float greenIntensity, float blueIntensity) {
    channel_copy(name, 0, greenIntensity, blueIntensity);
}

void USC_CALL PluginFillColorAllFramesRGB(int id, int red, int green, int blue) {
    PluginFillColorAllFrames(id, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillColorAllFramesRGBName(const USC_Char* name, int red, int green, int blue) {
    PluginFillColorAllFramesName(name, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillColorRGB(int id, int frame, int red, int green, int blue) {
    PluginFillColor(id, frame, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillColorRGBName(const USC_Char* name, int frame, int red, int green, int blue) {
    PluginFillColorName(name, frame, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillNonZeroColor(int id, int frame, int color) {
    masked(id, frame, true, color);
}

void USC_CALL PluginFillNonZeroColorAllFrames(int id, int color) {
    masked(id, std::nullopt, true, color);
}

void USC_CALL PluginFillNonZeroColorAllFramesName(const USC_Char* name, int color) {
    masked(name, std::nullopt, true, color);
}

void USC_CALL PluginFillNonZeroColorAllFramesRGB(int id, int red, int green, int blue) {
    masked(id, std::nullopt, true, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillNonZeroColorAllFramesRGBName(const USC_Char* name, int red, int green, int blue) {
    masked(name, std::nullopt, true, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillNonZeroColorName(const USC_Char* name, int frame, int color) {
    masked(name, frame, true, color);
}

void USC_CALL PluginFillNonZeroColorRGB(int id, int frame, int red, int green, int blue) {
    masked(id, frame, true, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillNonZeroColorRGBName(const USC_Char* name, int frame, int red, int green, int blue) {
    masked(name, frame, true, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillRandomColors(int id, int frame) {
    pixels(id, frame, [](int) { return noise(false); });
}

void USC_CALL PluginFillRandomColorsAllFrames(int id) {
    pixels(id, std::nullopt, [](int) { return noise(false); });
}

void USC_CALL PluginFillRandomColorsAllFramesName(const USC_Char* name) {
    pixels(name, std::nullopt, [](int) { return noise(false); });
}

void USC_CALL PluginFillRandomColorsBlackAndWhite(int id, int frame) {
    pixels(id, frame, [](int) { return noise(true); });
}

void USC_CALL PluginFillRandomColorsBlackAndWhiteAllFrames(int id) {
    pixels(id, std::nullopt, [](int) { return noise(true); });
}

void USC_CALL PluginFillRandomColorsBlackAndWhiteAllFramesName(const USC_Char* name) {
    pixels(name, std::nullopt, [](int) { return noise(true); });
}

void USC_CALL PluginFillRandomColorsBlackAndWhiteName(const USC_Char* name, int frame) {
    pixels(name, frame, [](int) { return noise(true); });
}

void USC_CALL PluginFillRandomColorsName(const USC_Char* name, int frame) {
    pixels(name, frame, [](int) { return noise(false); });
}

void USC_CALL PluginFillThresholdColors(int id, int frame, int threshold, int color) {
    fill_threshold(id, frame, threshold, threshold, threshold, color);
}

void USC_CALL PluginFillThresholdColorsAllFrames(int id, int threshold, int color) {
    fill_threshold(id, std::nullopt, threshold, threshold, threshold, color);
}

void USC_CALL PluginFillThresholdColorsAllFramesName(const USC_Char* name, int threshold, int color) {
    fill_threshold(name, std::nullopt, threshold, threshold, threshold, color);
}

void USC_CALL PluginFillThresholdColorsAllFramesRGB(int id, int threshold, int red, int green, int blue) {
    fill_threshold(id, std::nullopt, threshold, threshold, threshold, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillThresholdColorsAllFramesRGBName(const USC_Char* name, int threshold, int red, int green,
        int blue) {
    fill_threshold(name, std::nullopt, threshold, threshold, threshold, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillThresholdColorsMinMaxAllFramesRGB(int id, int minThreshold, int minRed, int minGreen,
        int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    range(id, std::nullopt, false, minThreshold, PluginGetRGB(minRed, minGreen, minBlue), maxThreshold,
            PluginGetRGB(maxRed, maxGreen, maxBlue));
}

void USC_CALL PluginFillThresholdColorsMinMaxAllFramesRGBName(const USC_Char* name, int minThreshold, int minRed,
        int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    range(name, std::nullopt, false, minThreshold, PluginGetRGB(minRed, minGreen, minBlue), maxThreshold,
            PluginGetRGB(maxRed, maxGreen, maxBlue));
}

void USC_CALL PluginFillThresholdColorsMinMaxRGB(int id, int frame, int minThreshold, int minRed, int minGreen,
        int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    range(id, frame, false, minThreshold, PluginGetRGB(minRed, minGreen, minBlue), maxThreshold,
            PluginGetRGB(maxRed, maxGreen, maxBlue));
}

void USC_CALL PluginFillThresholdColorsMinMaxRGBName(const USC_Char* name, int frame, int minThreshold, int minRed,
        int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    range(name, frame, false, minThreshold, PluginGetRGB(minRed, minGreen, minBlue), maxThreshold,
            PluginGetRGB(maxRed, maxGreen, maxBlue));
}

void USC_CALL PluginFillThresholdColorsName(const USC_Char* name, int frame, int threshold, int color) {
    fill_threshold(name, frame, threshold, threshold, threshold, color);
}

void USC_CALL PluginFillThresholdColorsRGB(int id, int frame, int threshold, int red, int green, int blue) {
    fill_threshold(id, frame, threshold, threshold, threshold, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillThresholdColorsRGBName(const USC_Char* name, int frame, int threshold, int red, int green,
        int blue) {
    fill_threshold(name, frame, threshold, threshold, threshold, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillThresholdRGBColorsAllFramesRGB(int id, int redThreshold, int greenThreshold,
        int blueThreshold, int red, int green, int blue) {
    fill_threshold(id, std::nullopt, redThreshold, greenThreshold, blueThreshold, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillThresholdRGBColorsAllFramesRGBName(const USC_Char* name, int redThreshold,
        int greenThreshold, int blueThreshold, int red, int green, int blue) {
    fill_threshold(name, std::nullopt, redThreshold, greenThreshold, blueThreshold, PluginGetRGB(red, green,
            blue));
}

void USC_CALL PluginFillThresholdRGBColorsRGB(int id, int frame, int redThreshold, int greenThreshold,
        int blueThreshold, int red, int green, int blue) {
    fill_threshold(id, frame, redThreshold, greenThreshold, blueThreshold, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillThresholdRGBColorsRGBName(const USC_Char* name, int frame, int redThreshold,
        int greenThreshold, int blueThreshold, int red, int green, int blue) {
    fill_threshold(name, frame, redThreshold, greenThreshold, blueThreshold, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillZeroColor(int id, int frame, int color) {
    masked(id, frame, false, color);
}

void USC_CALL PluginFillZeroColorAllFrames(int id, int color) {
    masked(id, std::nullopt, false, color);
}

void USC_CALL PluginFillZeroColorAllFramesName(const USC_Char* name, int color) {
    masked(name, std::nullopt, false, color);
}

void USC_CALL PluginFillZeroColorAllFramesRGB(int id, int red, int green, int blue) {
    masked(id, std::nullopt, false, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillZeroColorAllFramesRGBName(const USC_Char* name, int red, int green, int blue) {
    masked(name, std::nullopt, false, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillZeroColorName(const USC_Char* name, int frame, int color) {
    masked(name, frame, false, color);
}

void USC_CALL PluginFillZeroColorRGB(int id, int frame, int red, int green, int blue) {
    masked(id, frame, false, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginFillZeroColorRGBName(const USC_Char* name, int frame, int red, int green, int blue) {
    masked(name, frame, false, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginInvertColors(int id, int frame) {
    pixels(id, frame, [](int c) { return c ^ 0xffffff; });
}

void USC_CALL PluginInvertColorsAllFrames(int id) {
    pixels(id, std::nullopt, [](int c) { return c ^ 0xffffff; });
}

void USC_CALL PluginInvertColorsAllFramesName(const USC_Char* name) {
    pixels(name, std::nullopt, [](int c) { return c ^ 0xffffff; });
}

void USC_CALL PluginInvertColorsName(const USC_Char* name, int frame) {
    pixels(name, frame, [](int c) { return c ^ 0xffffff; });
}

void USC_CALL PluginMakeBlankFramesRandom(int id, int count, float seconds) {
    random_frames(id, count, seconds, false);
}

void USC_CALL PluginMakeBlankFramesRandomBlackAndWhite(int id, int count, float seconds) {
    random_frames(id, count, seconds, true);
}

void USC_CALL PluginMakeBlankFramesRandomBlackAndWhiteName(const USC_Char* name, int count, float seconds) {
    random_frames(name, count, seconds, true);
}

void USC_CALL PluginMakeBlankFramesRandomName(const USC_Char* name, int count, float seconds) {
    random_frames(name, count, seconds, false);
}

void USC_CALL PluginMakeBlankFramesRGB(int id, int count, float seconds, int red, int green, int blue) {
    PluginMakeBlankFrames(id, count, seconds, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginMakeBlankFramesRGBName(const USC_Char* name, int count, float seconds, int red, int green,
        int blue) {
    PluginMakeBlankFramesName(name, count, seconds, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginMultiplyColorLerpAllFrames(int id, int color1, int color2) {
    gradient(id, color1, color2);
}

void USC_CALL PluginMultiplyColorLerpAllFramesName(const USC_Char* name, int color1, int color2) {
    gradient(name, color1, color2);
}

void USC_CALL PluginMultiplyIntensity(int id, int frame, float intensity) {
    gain(id, frame, intensity);
}

void USC_CALL PluginMultiplyIntensityAllFrames(int id, float intensity) {
    gain(id, std::nullopt, intensity);
}

void USC_CALL PluginMultiplyIntensityAllFramesName(const USC_Char* name, float intensity) {
    gain(name, std::nullopt, intensity);
}

void USC_CALL PluginMultiplyIntensityAllFramesRGB(int id, int red, int green, int blue) {
    color_gain(id, std::nullopt, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginMultiplyIntensityAllFramesRGBName(const USC_Char* name, int red, int green, int blue) {
    color_gain(name, std::nullopt, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginMultiplyIntensityColor(int id, int frame, int color) {
    color_gain(id, frame, color);
}

void USC_CALL PluginMultiplyIntensityColorAllFrames(int id, int color) {
    color_gain(id, std::nullopt, color);
}

void USC_CALL PluginMultiplyIntensityColorAllFramesName(const USC_Char* name, int color) {
    color_gain(name, std::nullopt, color);
}

void USC_CALL PluginMultiplyIntensityColorName(const USC_Char* name, int frame, int color) {
    color_gain(name, frame, color);
}

void USC_CALL PluginMultiplyIntensityName(const USC_Char* name, int frame, float intensity) {
    gain(name, frame, intensity);
}

void USC_CALL PluginMultiplyIntensityRGB(int id, int frame, int red, int green, int blue) {
    color_gain(id, frame, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginMultiplyIntensityRGBName(const USC_Char* name, int frame, int red, int green, int blue) {
    color_gain(name, frame, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginMultiplyNonZeroTargetColorLerp(int id, int frame, int color1, int color2) {
    colorize(id, frame, true, color1, color2);
}

void USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFrames(int id, int color1, int color2) {
    colorize(id, std::nullopt, true, color1, color2);
}

void USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesName(const USC_Char* name, int color1, int color2) {
    colorize(name, std::nullopt, true, color1, color2);
}

void USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesRGB(int id, int red1, int green1, int blue1, int red2,
        int green2, int blue2) {
    colorize(id, std::nullopt, true, PluginGetRGB(red1, green1, blue1), PluginGetRGB(red2, green2, blue2));
}

void USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesRGBName(const USC_Char* name, int red1, int green1,
        int blue1, int red2, int green2, int blue2) {
    colorize(name, std::nullopt, true, PluginGetRGB(red1, green1, blue1), PluginGetRGB(red2, green2, blue2));
}

void USC_CALL PluginMultiplyTargetColorLerp(int id, int frame, int color1, int color2) {
    colorize(id, frame, false, color1, color2);
}

void USC_CALL PluginMultiplyTargetColorLerpAllFrames(int id, int color1, int color2) {
    colorize(id, std::nullopt, false, color1, color2);
}

void USC_CALL PluginMultiplyTargetColorLerpAllFramesName(const USC_Char* name, int color1, int color2) {
    colorize(name, std::nullopt, false, color1, color2);
}

void USC_CALL PluginMultiplyTargetColorLerpAllFramesRGB(int id, int red1, int green1, int blue1, int red2,
        int green2, int blue2) {
    colorize(id, std::nullopt, false, PluginGetRGB(red1, green1, blue1), PluginGetRGB(red2, green2, blue2));
}

void USC_CALL PluginMultiplyTargetColorLerpAllFramesRGBName(const USC_Char* name, int red1, int green1, int blue1,
        int red2, int green2, int blue2) {
    colorize(name, std::nullopt, false, PluginGetRGB(red1, green1, blue1), PluginGetRGB(red2, green2, blue2));
}

void USC_CALL PluginMultiplyTargetColorLerpName(const USC_Char* name, int frame, int color1, int color2) {
    colorize(name, frame, false, color1, color2);
}

void USC_CALL PluginOffsetColors(int id, int frame, int red, int green, int blue) {
    offset_rgb(id, frame, false, red, green, blue);
}

void USC_CALL PluginOffsetColorsAllFrames(int id, int red, int green, int blue) {
    offset_rgb(id, std::nullopt, false, red, green, blue);
}

void USC_CALL PluginOffsetColorsAllFramesName(const USC_Char* name, int red, int green, int blue) {
    offset_rgb(name, std::nullopt, false, red, green, blue);
}

void USC_CALL PluginOffsetColorsName(const USC_Char* name, int frame, int red, int green, int blue) {
    offset_rgb(name, frame, false, red, green, blue);
}

void USC_CALL PluginOffsetNonZeroColors(int id, int frame, int red, int green, int blue) {
    offset_rgb(id, frame, true, red, green, blue);
}

void USC_CALL PluginOffsetNonZeroColorsAllFrames(int id, int red, int green, int blue) {
    offset_rgb(id, std::nullopt, true, red, green, blue);
}

void USC_CALL PluginOffsetNonZeroColorsAllFramesName(const USC_Char* name, int red, int green, int blue) {
    offset_rgb(name, std::nullopt, true, red, green, blue);
}

void USC_CALL PluginOffsetNonZeroColorsName(const USC_Char* name, int frame, int red, int green, int blue) {
    offset_rgb(name, frame, true, red, green, blue);
}

void USC_CALL PluginSetChromaCustomColorAllFrames(int id) {
    custom_mode(id, true);
}

void USC_CALL PluginSetChromaCustomColorAllFramesName(const USC_Char* name) {
    custom_mode(name, true);
}

void USC_CALL PluginSetChromaCustomFlag(int id, bool flag) {
    custom_mode(id, flag);
}

void USC_CALL PluginSetChromaCustomFlagName(const USC_Char* name, bool flag) {
    custom_mode(name, flag);
}

void USC_CALL PluginSetKeyColorAllFramesRGB(int id, int key, int red, int green, int blue) {
    PluginSetKeyColorAllFrames(id, key, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginSetKeyColorAllFramesRGBName(const USC_Char* name, int key, int red, int green, int blue) {
    PluginSetKeyColorAllFramesName(name, key, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginSetKeyColorRGB(int id, int frame, int key, int red, int green, int blue) {
    PluginSetKeyColor(id, frame, key, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginSetKeyColorRGBName(const USC_Char* name, int frame, int key, int red, int green, int blue) {
    PluginSetKeyColorName(name, frame, key, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginSetKeyNonZeroColor(int id, int frame, int key, int color) {
    set_keys(id, frame, &key, 1, color, KeyMask::Lit);
}

void USC_CALL PluginSetKeyNonZeroColorName(const USC_Char* name, int frame, int key, int color) {
    set_keys(name, frame, &key, 1, color, KeyMask::Lit);
}

void USC_CALL PluginSetKeyNonZeroColorRGB(int id, int frame, int key, int red, int green, int blue) {
    set_keys(id, frame, &key, 1, PluginGetRGB(red, green, blue), KeyMask::Lit);
}

void USC_CALL PluginSetKeyNonZeroColorRGBName(const USC_Char* name, int frame, int key, int red, int green,
        int blue) {
    set_keys(name, frame, &key, 1, PluginGetRGB(red, green, blue), KeyMask::Lit);
}

void USC_CALL PluginSetKeyRowColumnColorName(const USC_Char* name, int frame, int row, int column, int color) {
    if (row >= 0 && row < 6 && column >= 0 && column < 22)
        PluginSetKeyColorName(name, frame, (row << 8) | column, color);
}

void USC_CALL PluginSetKeysColorAllFramesRGB(int id, const int* keys, int key_count, int red, int green, int blue) {
    PluginSetKeysColorAllFrames(id, keys, key_count, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginSetKeysColorAllFramesRGBName(const USC_Char* name, const int* keys, int key_count, int red,
        int green, int blue) {
    PluginSetKeysColorAllFramesName(name, keys, key_count, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginSetKeysColorRGB(int id, int frame, const int* keys, int key_count, int red, int green,
        int blue) {
    PluginSetKeysColor(id, frame, keys, key_count, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginSetKeysColorRGBName(const USC_Char* name, int frame, const int* keys, int key_count, int red,
        int green, int blue) {
    PluginSetKeysColorName(name, frame, keys, key_count, PluginGetRGB(red, green, blue));
}

void USC_CALL PluginSetKeysNonZeroColor(int id, int frame, const int* keys, int key_count, int color) {
    set_keys(id, frame, keys, key_count, color, KeyMask::Lit);
}

void USC_CALL PluginSetKeysNonZeroColorAllFrames(int id, const int* keys, int key_count, int color) {
    set_keys(id, std::nullopt, keys, key_count, color, KeyMask::Lit);
}

void USC_CALL PluginSetKeysNonZeroColorAllFramesName(const USC_Char* name, const int* keys, int key_count,
        int color) {
    set_keys(name, std::nullopt, keys, key_count, color, KeyMask::Lit);
}

void USC_CALL PluginSetKeysNonZeroColorName(const USC_Char* name, int frame, const int* keys, int key_count,
        int color) {
    set_keys(name, frame, keys, key_count, color, KeyMask::Lit);
}

void USC_CALL PluginSetKeysNonZeroColorRGB(int id, int frame, const int* keys, int key_count, int red, int green,
        int blue) {
    set_keys(id, frame, keys, key_count, PluginGetRGB(red, green, blue), KeyMask::Lit);
}

void USC_CALL PluginSetKeysNonZeroColorRGBName(const USC_Char* name, int frame, const int* keys, int key_count,
        int red, int green, int blue) {
    set_keys(name, frame, keys, key_count, PluginGetRGB(red, green, blue), KeyMask::Lit);
}

void USC_CALL PluginSetKeysZeroColor(int id, int frame, const int* keys, int key_count, int color) {
    set_keys(id, frame, keys, key_count, color, KeyMask::Black);
}

void USC_CALL PluginSetKeysZeroColorAllFrames(int id, const int* keys, int key_count, int color) {
    set_keys(id, std::nullopt, keys, key_count, color, KeyMask::Black);
}

void USC_CALL PluginSetKeysZeroColorAllFramesName(const USC_Char* name, const int* keys, int key_count, int color) {
    set_keys(name, std::nullopt, keys, key_count, color, KeyMask::Black);
}

void USC_CALL PluginSetKeysZeroColorAllFramesRGB(int id, const int* keys, int key_count, int red, int green,
        int blue) {
    set_keys(id, std::nullopt, keys, key_count, PluginGetRGB(red, green, blue), KeyMask::Black);
}

void USC_CALL PluginSetKeysZeroColorAllFramesRGBName(const USC_Char* name, const int* keys, int key_count, int red,
        int green, int blue) {
    set_keys(name, std::nullopt, keys, key_count, PluginGetRGB(red, green, blue), KeyMask::Black);
}

void USC_CALL PluginSetKeysZeroColorName(const USC_Char* name, int frame, const int* keys, int key_count,
        int color) {
    set_keys(name, frame, keys, key_count, color, KeyMask::Black);
}

void USC_CALL PluginSetKeysZeroColorRGB(int id, int frame, const int* keys, int key_count, int red, int green,
        int blue) {
    set_keys(id, frame, keys, key_count, PluginGetRGB(red, green, blue), KeyMask::Black);
}

void USC_CALL PluginSetKeysZeroColorRGBName(const USC_Char* name, int frame, const int* keys, int key_count,
        int red, int green, int blue) {
    set_keys(name, frame, keys, key_count, PluginGetRGB(red, green, blue), KeyMask::Black);
}

void USC_CALL PluginSetKeyZeroColor(int id, int frame, int key, int color) {
    set_keys(id, frame, &key, 1, color, KeyMask::Black);
}

void USC_CALL PluginSetKeyZeroColorName(const USC_Char* name, int frame, int key, int color) {
    set_keys(name, frame, &key, 1, color, KeyMask::Black);
}

void USC_CALL PluginSetKeyZeroColorRGB(int id, int frame, int key, int red, int green, int blue) {
    set_keys(id, frame, &key, 1, PluginGetRGB(red, green, blue), KeyMask::Black);
}

void USC_CALL PluginSetKeyZeroColorRGBName(const USC_Char* name, int frame, int key, int red, int green, int blue) {
    set_keys(name, frame, &key, 1, PluginGetRGB(red, green, blue), KeyMask::Black);
}

void USC_CALL PluginSubtractThresholdColorsMinMaxAllFramesRGB(int id, int minThreshold, int minRed, int minGreen,
        int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    range(id, std::nullopt, true, minThreshold, PluginGetRGB(minRed, minGreen, minBlue), maxThreshold,
            PluginGetRGB(maxRed, maxGreen, maxBlue));
}

void USC_CALL PluginSubtractThresholdColorsMinMaxAllFramesRGBName(const USC_Char* name, int minThreshold,
        int minRed, int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    range(name, std::nullopt, true, minThreshold, PluginGetRGB(minRed, minGreen, minBlue), maxThreshold,
            PluginGetRGB(maxRed, maxGreen, maxBlue));
}

void USC_CALL PluginSubtractThresholdColorsMinMaxRGB(int id, int frame, int minThreshold, int minRed, int minGreen,
        int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    range(id, frame, true, minThreshold, PluginGetRGB(minRed, minGreen, minBlue), maxThreshold,
            PluginGetRGB(maxRed, maxGreen, maxBlue));
}

void USC_CALL PluginSubtractThresholdColorsMinMaxRGBName(const USC_Char* name, int frame, int minThreshold,
        int minRed, int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    range(name, frame, true, minThreshold, PluginGetRGB(minRed, minGreen, minBlue), maxThreshold,
            PluginGetRGB(maxRed, maxGreen, maxBlue));
}
