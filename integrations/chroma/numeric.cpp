// Checked conversions for engines that pass numbers as doubles. Match the
// typed API's parameter types before narrowing any argument. In particular,
// NaNs and fractions must never turn into another valid animation or device.
#include "client.h"

#include <cmath>
#include <limits>
#include <type_traits>

namespace {

template<class T, class U>
bool accepts(U value) {
    if constexpr (std::is_same_v<T, U>) {
        return true;
    } else if constexpr (std::is_same_v<T, bool>) {
        return value == 0 || value == 1;
    } else if constexpr (std::is_same_v<T, int>) {
        return (std::numeric_limits<int>::min)() <= value && value <= (std::numeric_limits<int>::max)()
            && value == std::trunc(value);
    } else {
        static_assert(std::is_same_v<T, float> && std::is_same_v<U, double>);
        return std::abs(value) <= (std::numeric_limits<float>::max)()
            && (value == 0 || static_cast<float>(value) != 0);
    }
}

template<class R, class... T, class... U>
double dispatch(R (USC_CALL *fn)(T...), U... args) {
    if (!(accepts<T>(args) && ...)) return -1;
    if constexpr (std::is_void_v<R>) {
        fn(static_cast<T>(args)...);
        return 0;
    } else {
        return static_cast<double>(fn(static_cast<T>(args)...));
    }
}

// The four-argument scripting interface flattens (row, column) with the
// current canvas width. Resolve both the clip and its bounds in one edit.
int set_cell(const USC_Char* name, int frame, int index, int color) {
    using namespace chroma;
    if (index < 0 || !rgb(color)) return -1;
    int result = -1;
    auto status = invoke([&](Session& s) {
        Clip& clip = ClipRef(name).get(s.player);
        if (clip.target.type != USC_2D || index >= clip.target.count()) return;
        Sample& sample = clip.at(frame);
        sample.colors[index] = color;
        sample.encoded.reset();
        result = 0;
    });
    return status == USC_SUCCESS ? result : -1;
}

} // namespace

double USC_CALL PluginAddNonZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginAddNonZeroAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginAddNonZeroAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset) {
    return dispatch(PluginAddNonZeroAllKeysAllFramesOffsetName, sourceAnimation, targetAnimation, offset);
}

double USC_CALL PluginAddNonZeroAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset) {
    return dispatch(PluginAddNonZeroAllKeysOffsetName, sourceAnimation, targetAnimation, frame, offset);
}

double USC_CALL PluginAddNonZeroTargetAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginAddNonZeroTargetAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginAddNonZeroTargetAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset) {
    return dispatch(PluginAddNonZeroTargetAllKeysAllFramesOffsetName, sourceAnimation, targetAnimation, offset);
}

double USC_CALL PluginAddNonZeroTargetAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset) {
    return dispatch(PluginAddNonZeroTargetAllKeysOffsetName, sourceAnimation, targetAnimation, frame, offset);
}

double USC_CALL PluginAppendAllFramesNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation) {
    return dispatch(PluginAppendAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginCloseAnimationD(double id) {
    return dispatch(PluginCloseAnimation, id);
}

double USC_CALL PluginCloseAnimationNameD(const USC_Char* name) {
    return dispatch(PluginCloseAnimationName, name);
}

double USC_CALL PluginCloseCompositeD(const USC_Char* name) {
    return dispatch(PluginCloseComposite, name);
}

double USC_CALL PluginCopyAnimationNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation) {
    return dispatch(PluginCopyAnimationName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginCopyBlueChannelAllFramesNameD(const USC_Char* name, double redIntensity,
        double greenIntensity) {
    return dispatch(PluginCopyBlueChannelAllFramesName, name, redIntensity, greenIntensity);
}

double USC_CALL PluginCopyGreenChannelAllFramesNameD(const USC_Char* name, double redIntensity,
        double blueIntensity) {
    return dispatch(PluginCopyGreenChannelAllFramesName, name, redIntensity, blueIntensity);
}

double USC_CALL PluginCopyKeyColorAllFramesNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation,
        double key) {
    return dispatch(PluginCopyKeyColorAllFramesName, sourceAnimation, targetAnimation, key);
}

double USC_CALL PluginCopyKeyColorAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double key, double offset) {
    return dispatch(PluginCopyKeyColorAllFramesOffsetName, sourceAnimation, targetAnimation, key, offset);
}

double USC_CALL PluginCopyKeyColorNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation,
        double frame, double key) {
    return dispatch(PluginCopyKeyColorName, sourceAnimation, targetAnimation, frame, key);
}

double USC_CALL PluginCopyNonZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginCopyNonZeroAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginCopyNonZeroAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset) {
    return dispatch(PluginCopyNonZeroAllKeysAllFramesOffsetName, sourceAnimation, targetAnimation, offset);
}

double USC_CALL PluginCopyNonZeroAllKeysNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation,
        double frame) {
    return dispatch(PluginCopyNonZeroAllKeysName, sourceAnimation, targetAnimation, frame);
}

double USC_CALL PluginCopyNonZeroAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset) {
    return dispatch(PluginCopyNonZeroAllKeysOffsetName, sourceAnimation, targetAnimation, frame, offset);
}

double USC_CALL PluginCopyNonZeroKeyColorNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation,
        double frame, double key) {
    return dispatch(PluginCopyNonZeroKeyColorName, sourceAnimation, targetAnimation, frame, key);
}

double USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginCopyNonZeroTargetAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset) {
    return dispatch(PluginCopyNonZeroTargetAllKeysAllFramesOffsetName, sourceAnimation, targetAnimation, offset);
}

double USC_CALL PluginCopyNonZeroTargetAllKeysNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame) {
    return dispatch(PluginCopyNonZeroTargetAllKeysName, sourceAnimation, targetAnimation, frame);
}

double USC_CALL PluginCopyNonZeroTargetAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset) {
    return dispatch(PluginCopyNonZeroTargetAllKeysOffsetName, sourceAnimation, targetAnimation, frame, offset);
}

double USC_CALL PluginCopyNonZeroTargetZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginCopyNonZeroTargetZeroAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginCopyRedChannelAllFramesNameD(const USC_Char* name, double greenIntensity,
        double blueIntensity) {
    return dispatch(PluginCopyRedChannelAllFramesName, name, greenIntensity, blueIntensity);
}

double USC_CALL PluginCopyZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginCopyZeroAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginCopyZeroAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset) {
    return dispatch(PluginCopyZeroAllKeysAllFramesOffsetName, sourceAnimation, targetAnimation, offset);
}

double USC_CALL PluginCopyZeroKeyColorNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation,
        double frame, double key) {
    return dispatch(PluginCopyZeroKeyColorName, sourceAnimation, targetAnimation, frame, key);
}

double USC_CALL PluginCopyZeroTargetAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginCopyZeroTargetAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginDuplicateFirstFrameNameD(const USC_Char* name, double count) {
    return dispatch(PluginDuplicateFirstFrameName, name, count);
}

double USC_CALL PluginDuplicateFramesNameD(const USC_Char* name) {
    return dispatch(PluginDuplicateFramesName, name);
}

double USC_CALL PluginDuplicateMirrorFramesNameD(const USC_Char* name) {
    return dispatch(PluginDuplicateMirrorFramesName, name);
}

double USC_CALL PluginFadeEndFramesNameD(const USC_Char* name, double fade) {
    return dispatch(PluginFadeEndFramesName, name, fade);
}

double USC_CALL PluginFadeStartFramesNameD(const USC_Char* name, double fade) {
    return dispatch(PluginFadeStartFramesName, name, fade);
}

double USC_CALL PluginFillColorAllFramesNameD(const USC_Char* name, double color) {
    return dispatch(PluginFillColorAllFramesName, name, color);
}

double USC_CALL PluginFillColorAllFramesRGBNameD(const USC_Char* name, double red, double green, double blue) {
    return dispatch(PluginFillColorAllFramesRGBName, name, red, green, blue);
}

double USC_CALL PluginFillColorNameD(const USC_Char* name, double frame, double color) {
    return dispatch(PluginFillColorName, name, frame, color);
}

double USC_CALL PluginFillColorRGBNameD(const USC_Char* name, double frame, double red, double green, double blue) {
    return dispatch(PluginFillColorRGBName, name, frame, red, green, blue);
}

double USC_CALL PluginFillNonZeroColorAllFramesNameD(const USC_Char* name, double color) {
    return dispatch(PluginFillNonZeroColorAllFramesName, name, color);
}

double USC_CALL PluginFillNonZeroColorAllFramesRGBNameD(const USC_Char* name, double red, double green,
        double blue) {
    return dispatch(PluginFillNonZeroColorAllFramesRGBName, name, red, green, blue);
}

double USC_CALL PluginFillNonZeroColorNameD(const USC_Char* name, double frame, double color) {
    return dispatch(PluginFillNonZeroColorName, name, frame, color);
}

double USC_CALL PluginFillNonZeroColorRGBNameD(const USC_Char* name, double frame, double red, double green,
        double blue) {
    return dispatch(PluginFillNonZeroColorRGBName, name, frame, red, green, blue);
}

double USC_CALL PluginFillRandomColorsAllFramesNameD(const USC_Char* name) {
    return dispatch(PluginFillRandomColorsAllFramesName, name);
}

double USC_CALL PluginFillRandomColorsBlackAndWhiteAllFramesNameD(const USC_Char* name) {
    return dispatch(PluginFillRandomColorsBlackAndWhiteAllFramesName, name);
}

double USC_CALL PluginFillRandomColorsBlackAndWhiteNameD(const USC_Char* name, double frame) {
    return dispatch(PluginFillRandomColorsBlackAndWhiteName, name, frame);
}

double USC_CALL PluginFillRandomColorsNameD(const USC_Char* name, double frame) {
    return dispatch(PluginFillRandomColorsName, name, frame);
}

double USC_CALL PluginFillThresholdColorsAllFramesNameD(const USC_Char* name, double threshold, double color) {
    return dispatch(PluginFillThresholdColorsAllFramesName, name, threshold, color);
}

double USC_CALL PluginFillThresholdColorsAllFramesRGBNameD(const USC_Char* name, double threshold, double red,
        double green, double blue) {
    return dispatch(PluginFillThresholdColorsAllFramesRGBName, name, threshold, red, green, blue);
}

double USC_CALL PluginFillThresholdColorsMinMaxAllFramesRGBNameD(const USC_Char* name, double minThreshold,
        double minRed, double minGreen, double minBlue, double maxThreshold, double maxRed, double maxGreen,
        double maxBlue) {
    return dispatch(PluginFillThresholdColorsMinMaxAllFramesRGBName, name, minThreshold, minRed, minGreen,
            minBlue, maxThreshold, maxRed, maxGreen, maxBlue);
}

double USC_CALL PluginFillThresholdColorsMinMaxRGBNameD(const USC_Char* name, double frame, double minThreshold,
        double minRed, double minGreen, double minBlue, double maxThreshold, double maxRed, double maxGreen,
        double maxBlue) {
    return dispatch(PluginFillThresholdColorsMinMaxRGBName, name, frame, minThreshold, minRed, minGreen, minBlue,
            maxThreshold, maxRed, maxGreen, maxBlue);
}

double USC_CALL PluginFillThresholdColorsNameD(const USC_Char* name, double frame, double threshold, double color) {
    return dispatch(PluginFillThresholdColorsName, name, frame, threshold, color);
}

double USC_CALL PluginFillThresholdColorsRGBNameD(const USC_Char* name, double frame, double threshold, double red,
        double green, double blue) {
    return dispatch(PluginFillThresholdColorsRGBName, name, frame, threshold, red, green, blue);
}

double USC_CALL PluginFillThresholdRGBColorsAllFramesRGBNameD(const USC_Char* name, double redThreshold,
        double greenThreshold, double blueThreshold, double red, double green, double blue) {
    return dispatch(PluginFillThresholdRGBColorsAllFramesRGBName, name, redThreshold, greenThreshold,
            blueThreshold, red, green, blue);
}

double USC_CALL PluginFillThresholdRGBColorsRGBNameD(const USC_Char* name, double frame, double redThreshold,
        double greenThreshold, double blueThreshold, double red, double green, double blue) {
    return dispatch(PluginFillThresholdRGBColorsRGBName, name, frame, redThreshold, greenThreshold, blueThreshold,
            red, green, blue);
}

double USC_CALL PluginFillZeroColorAllFramesNameD(const USC_Char* name, double color) {
    return dispatch(PluginFillZeroColorAllFramesName, name, color);
}

double USC_CALL PluginFillZeroColorAllFramesRGBNameD(const USC_Char* name, double red, double green, double blue) {
    return dispatch(PluginFillZeroColorAllFramesRGBName, name, red, green, blue);
}

double USC_CALL PluginFillZeroColorNameD(const USC_Char* name, double frame, double color) {
    return dispatch(PluginFillZeroColorName, name, frame, color);
}

double USC_CALL PluginFillZeroColorRGBNameD(const USC_Char* name, double frame, double red, double green,
        double blue) {
    return dispatch(PluginFillZeroColorRGBName, name, frame, red, green, blue);
}

double USC_CALL PluginGet1DColorNameD(const USC_Char* name, double frame, double led) {
    return dispatch(PluginGet1DColorName, name, frame, led);
}

double USC_CALL PluginGet2DColorNameD(const USC_Char* name, double frame, double row, double column) {
    return dispatch(PluginGet2DColorName, name, frame, row, column);
}

double USC_CALL PluginGetAnimationD(const USC_Char* name) {
    return dispatch(PluginGetAnimation, name);
}

double USC_CALL PluginGetCurrentFrameNameD(const USC_Char* name) {
    return dispatch(PluginGetCurrentFrameName, name);
}

double USC_CALL PluginGetDeviceNameD(const USC_Char* name) {
    return dispatch(PluginGetDeviceName, name);
}

double USC_CALL PluginGetDeviceTypeNameD(const USC_Char* name) {
    return dispatch(PluginGetDeviceTypeName, name);
}

double USC_CALL PluginGetFrameCountNameD(const USC_Char* name) {
    return dispatch(PluginGetFrameCountName, name);
}

double USC_CALL PluginGetKeyColorD(const USC_Char* name, double frame, double key) {
    return dispatch(PluginGetKeyColorName, name, frame, key);
}

double USC_CALL PluginGetMaxColumnD(double device) {
    return dispatch(PluginGetMaxColumn, device);
}

double USC_CALL PluginGetMaxLedsD(double device) {
    return dispatch(PluginGetMaxLeds, device);
}

double USC_CALL PluginGetMaxRowD(double device) {
    return dispatch(PluginGetMaxRow, device);
}

double USC_CALL PluginGetRGBD(double red, double green, double blue) {
    return dispatch(PluginGetRGB, red, green, blue);
}

double USC_CALL PluginHasAnimationLoopNameD(const USC_Char* name) {
    return dispatch(PluginHasAnimationLoopName, name);
}

double USC_CALL PluginInitD(void) {
    return dispatch(PluginInit);
}

double USC_CALL PluginInsertDelayNameD(const USC_Char* name, double frame, double delay) {
    return dispatch(PluginInsertDelayName, name, frame, delay);
}

double USC_CALL PluginInsertFrameNameD(const USC_Char* name, double sourceFrame, double targetFrame) {
    return dispatch(PluginInsertFrameName, name, sourceFrame, targetFrame);
}

double USC_CALL PluginInvertColorsAllFramesNameD(const USC_Char* name) {
    return dispatch(PluginInvertColorsAllFramesName, name);
}

double USC_CALL PluginInvertColorsNameD(const USC_Char* name, double frame) {
    return dispatch(PluginInvertColorsName, name, frame);
}

double USC_CALL PluginIsAnimationPausedNameD(const USC_Char* name) {
    return dispatch(PluginIsAnimationPausedName, name);
}

double USC_CALL PluginIsDialogOpenD(void) {
    return dispatch(PluginIsDialogOpen);
}

double USC_CALL PluginIsInitializedD(void) {
    return dispatch(PluginIsInitialized);
}

double USC_CALL PluginIsPlatformSupportedD(void) {
    return dispatch(PluginIsPlatformSupported);
}

double USC_CALL PluginIsPlayingD(double id) {
    return dispatch(PluginIsPlaying, id);
}

double USC_CALL PluginIsPlayingNameD(const USC_Char* name) {
    return dispatch(PluginIsPlayingName, name);
}

double USC_CALL PluginIsPlayingTypeD(double deviceType, double device) {
    return dispatch(PluginIsPlayingType, deviceType, device);
}

double USC_CALL PluginLoadAnimationD(double id) {
    return dispatch(PluginLoadAnimation, id);
}

double USC_CALL PluginMakeBlankFramesNameD(const USC_Char* name, double count, double seconds, double color) {
    return dispatch(PluginMakeBlankFramesName, name, count, seconds, color);
}

double USC_CALL PluginMakeBlankFramesRandomBlackAndWhiteNameD(const USC_Char* name, double count, double seconds) {
    return dispatch(PluginMakeBlankFramesRandomBlackAndWhiteName, name, count, seconds);
}

double USC_CALL PluginMakeBlankFramesRandomNameD(const USC_Char* name, double count, double seconds) {
    return dispatch(PluginMakeBlankFramesRandomName, name, count, seconds);
}

double USC_CALL PluginMakeBlankFramesRGBNameD(const USC_Char* name, double count, double seconds, double red,
        double green, double blue) {
    return dispatch(PluginMakeBlankFramesRGBName, name, count, seconds, red, green, blue);
}

double USC_CALL PluginMultiplyColorLerpAllFramesNameD(const USC_Char* name, double color1, double color2) {
    return dispatch(PluginMultiplyColorLerpAllFramesName, name, color1, color2);
}

double USC_CALL PluginMultiplyIntensityAllFramesNameD(const USC_Char* name, double intensity) {
    return dispatch(PluginMultiplyIntensityAllFramesName, name, intensity);
}

double USC_CALL PluginMultiplyIntensityAllFramesRGBNameD(const USC_Char* name, double red, double green,
        double blue) {
    return dispatch(PluginMultiplyIntensityAllFramesRGBName, name, red, green, blue);
}

double USC_CALL PluginMultiplyIntensityColorAllFramesNameD(const USC_Char* name, double color) {
    return dispatch(PluginMultiplyIntensityColorAllFramesName, name, color);
}

double USC_CALL PluginMultiplyIntensityColorNameD(const USC_Char* name, double frame, double color) {
    return dispatch(PluginMultiplyIntensityColorName, name, frame, color);
}

double USC_CALL PluginMultiplyIntensityNameD(const USC_Char* name, double frame, double intensity) {
    return dispatch(PluginMultiplyIntensityName, name, frame, intensity);
}

double USC_CALL PluginMultiplyIntensityRGBNameD(const USC_Char* name, double frame, double red, double green,
        double blue) {
    return dispatch(PluginMultiplyIntensityRGBName, name, frame, red, green, blue);
}

double USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesNameD(const USC_Char* name, double color1,
        double color2) {
    return dispatch(PluginMultiplyNonZeroTargetColorLerpAllFramesName, name, color1, color2);
}

double USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesRGBNameD(const USC_Char* name, double red1,
        double green1, double blue1, double red2, double green2, double blue2) {
    return dispatch(PluginMultiplyNonZeroTargetColorLerpAllFramesRGBName, name, red1, green1, blue1, red2, green2,
            blue2);
}

double USC_CALL PluginMultiplyTargetColorLerpAllFramesNameD(const USC_Char* name, double color1, double color2) {
    return dispatch(PluginMultiplyTargetColorLerpAllFramesName, name, color1, color2);
}

double USC_CALL PluginMultiplyTargetColorLerpAllFramesRGBNameD(const USC_Char* name, double red1, double green1,
        double blue1, double red2, double green2, double blue2) {
    return dispatch(PluginMultiplyTargetColorLerpAllFramesRGBName, name, red1, green1, blue1, red2, green2, blue2);
}

double USC_CALL PluginOffsetColorsAllFramesNameD(const USC_Char* name, double red, double green, double blue) {
    return dispatch(PluginOffsetColorsAllFramesName, name, red, green, blue);
}

double USC_CALL PluginOffsetColorsNameD(const USC_Char* name, double frame, double red, double green, double blue) {
    return dispatch(PluginOffsetColorsName, name, frame, red, green, blue);
}

double USC_CALL PluginOffsetNonZeroColorsAllFramesNameD(const USC_Char* name, double red, double green,
        double blue) {
    return dispatch(PluginOffsetNonZeroColorsAllFramesName, name, red, green, blue);
}

double USC_CALL PluginOffsetNonZeroColorsNameD(const USC_Char* name, double frame, double red, double green,
        double blue) {
    return dispatch(PluginOffsetNonZeroColorsName, name, frame, red, green, blue);
}

double USC_CALL PluginOpenAnimationD(const USC_Char* name) {
    return dispatch(PluginOpenAnimation, name);
}

double USC_CALL PluginOpenEditorDialogD(const USC_Char* path) {
    return dispatch(PluginOpenEditorDialog, path);
}

double USC_CALL PluginOpenEditorDialogAndPlayD(const USC_Char* path) {
    return dispatch(PluginOpenEditorDialogAndPlay, path);
}

double USC_CALL PluginOverrideFrameDurationD(double id, double seconds) {
    return dispatch(PluginOverrideFrameDuration, id, seconds);
}

double USC_CALL PluginPauseAnimationNameD(const USC_Char* name) {
    return dispatch(PluginPauseAnimationName, name);
}

double USC_CALL PluginPlayAnimationD(double id) {
    return dispatch(PluginPlayAnimation, id);
}

double USC_CALL PluginPlayAnimationFrameNameD(const USC_Char* name, double frame, double loop) {
    return dispatch(PluginPlayAnimationFrameName, name, frame, loop);
}

double USC_CALL PluginPlayAnimationNameD(const USC_Char* name, double loop) {
    return dispatch(PluginPlayAnimationName, name, loop);
}

double USC_CALL PluginPlayCompositeD(const USC_Char* name, double loop) {
    return dispatch(PluginPlayComposite, name, loop);
}

double USC_CALL PluginPreviewFrameD(double id, double frame) {
    return dispatch(PluginPreviewFrame, id, frame);
}

double USC_CALL PluginReduceFramesNameD(const USC_Char* name, double n) {
    return dispatch(PluginReduceFramesName, name, n);
}

double USC_CALL PluginResumeAnimationNameD(const USC_Char* name, double loop) {
    return dispatch(PluginResumeAnimationName, name, loop);
}

double USC_CALL PluginReverseAllFramesNameD(const USC_Char* name) {
    return dispatch(PluginReverseAllFramesName, name);
}

double USC_CALL PluginSet1DColorNameD(const USC_Char* name, double frame, double led, double color) {
    return dispatch(PluginSet1DColorName, name, frame, led, color);
}

double USC_CALL PluginSet2DColorNameD(const USC_Char* name, double frame, double rowColumnIndex, double color) {
    return dispatch(set_cell, name, frame, rowColumnIndex, color);
}

double USC_CALL PluginSetChromaCustomColorAllFramesNameD(const USC_Char* name) {
    return dispatch(PluginSetChromaCustomColorAllFramesName, name);
}

double USC_CALL PluginSetChromaCustomFlagNameD(const USC_Char* name, double flag) {
    return dispatch(PluginSetChromaCustomFlagName, name, flag);
}

double USC_CALL PluginSetCurrentFrameNameD(const USC_Char* name, double frame) {
    return dispatch(PluginSetCurrentFrameName, name, frame);
}

double USC_CALL PluginSetKeyColorAllFramesNameD(const USC_Char* name, double key, double color) {
    return dispatch(PluginSetKeyColorAllFramesName, name, key, color);
}

double USC_CALL PluginSetKeyColorAllFramesRGBNameD(const USC_Char* name, double key, double red, double green,
        double blue) {
    return dispatch(PluginSetKeyColorAllFramesRGBName, name, key, red, green, blue);
}

double USC_CALL PluginSetKeyColorNameD(const USC_Char* name, double frame, double key, double color) {
    return dispatch(PluginSetKeyColorName, name, frame, key, color);
}

double USC_CALL PluginSetKeyColorRGBNameD(const USC_Char* name, double frame, double key, double red, double green,
        double blue) {
    return dispatch(PluginSetKeyColorRGBName, name, frame, key, red, green, blue);
}

double USC_CALL PluginSetKeyNonZeroColorNameD(const USC_Char* name, double frame, double key, double color) {
    return dispatch(PluginSetKeyNonZeroColorName, name, frame, key, color);
}

double USC_CALL PluginSetKeyNonZeroColorRGBNameD(const USC_Char* name, double frame, double key, double red,
        double green, double blue) {
    return dispatch(PluginSetKeyNonZeroColorRGBName, name, frame, key, red, green, blue);
}

double USC_CALL PluginSetKeyZeroColorNameD(const USC_Char* name, double frame, double key, double color) {
    return dispatch(PluginSetKeyZeroColorName, name, frame, key, color);
}

double USC_CALL PluginSetKeyZeroColorRGBNameD(const USC_Char* name, double frame, double key, double red,
        double green, double blue) {
    return dispatch(PluginSetKeyZeroColorRGBName, name, frame, key, red, green, blue);
}

double USC_CALL PluginStaticColorD(double deviceType, double device, double color) {
    return dispatch(PluginStaticColor, deviceType, device, color);
}

double USC_CALL PluginStopAnimationD(double id) {
    return dispatch(PluginStopAnimation, id);
}

double USC_CALL PluginStopAnimationNameD(const USC_Char* name) {
    return dispatch(PluginStopAnimationName, name);
}

double USC_CALL PluginStopAnimationTypeD(double deviceType, double device) {
    return dispatch(PluginStopAnimationType, deviceType, device);
}

double USC_CALL PluginStopCompositeD(const USC_Char* name) {
    return dispatch(PluginStopComposite, name);
}

double USC_CALL PluginSubtractNonZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginSubtractNonZeroAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginSubtractNonZeroAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset) {
    return dispatch(PluginSubtractNonZeroAllKeysAllFramesOffsetName, sourceAnimation, targetAnimation, offset);
}

double USC_CALL PluginSubtractNonZeroAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset) {
    return dispatch(PluginSubtractNonZeroAllKeysOffsetName, sourceAnimation, targetAnimation, frame, offset);
}

double USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation) {
    return dispatch(PluginSubtractNonZeroTargetAllKeysAllFramesName, sourceAnimation, targetAnimation);
}

double USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset) {
    return dispatch(PluginSubtractNonZeroTargetAllKeysAllFramesOffsetName, sourceAnimation, targetAnimation,
            offset);
}

double USC_CALL PluginSubtractNonZeroTargetAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset) {
    return dispatch(PluginSubtractNonZeroTargetAllKeysOffsetName, sourceAnimation, targetAnimation, frame, offset);
}

double USC_CALL PluginSubtractThresholdColorsMinMaxAllFramesRGBNameD(const USC_Char* name, double minThreshold,
        double minRed, double minGreen, double minBlue, double maxThreshold, double maxRed, double maxGreen,
        double maxBlue) {
    return dispatch(PluginSubtractThresholdColorsMinMaxAllFramesRGBName, name, minThreshold, minRed, minGreen,
            minBlue, maxThreshold, maxRed, maxGreen, maxBlue);
}

double USC_CALL PluginSubtractThresholdColorsMinMaxRGBNameD(const USC_Char* name, int frame, int minThreshold,
        int minRed, int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue) {
    return dispatch(PluginSubtractThresholdColorsMinMaxRGBName, name, frame, minThreshold, minRed, minGreen,
            minBlue, maxThreshold, maxRed, maxGreen, maxBlue);
}

double USC_CALL PluginTrimEndFramesNameD(const USC_Char* name, double lastFrameId) {
    return dispatch(PluginTrimEndFramesName, name, lastFrameId);
}

double USC_CALL PluginTrimFrameNameD(const USC_Char* name, double frame) {
    return dispatch(PluginTrimFrameName, name, frame);
}

double USC_CALL PluginTrimStartFramesNameD(const USC_Char* name, double numberOfFrames) {
    return dispatch(PluginTrimStartFramesName, name, numberOfFrames);
}

double USC_CALL PluginUninitD(void) {
    return dispatch(PluginUninit);
}

double USC_CALL PluginUnloadAnimationD(double id) {
    return dispatch(PluginUnloadAnimation, id);
}
