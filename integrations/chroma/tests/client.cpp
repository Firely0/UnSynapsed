// Runtime ABI tests. Load only the in-tree targets and use a private test
// registration port. Production checks never call Init/InitSDK.
#include "UnSynapsedChroma.h"
#include "UnSynapsedChromaLoader.h"
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <climits>
#include <cstring>
#ifndef _WIN32
#include <dlfcn.h>
#endif
#include <bit>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <initializer_list>
#include <limits>
#include <string_view>
#include <thread>
#include <vector>

static_assert(sizeof(USC_AppInfo) == 3592 && offsetof(USC_AppInfo, supported) == 3584);
static_assert(sizeof(USC_Result) == 4 && sizeof(USC_Guid) == 16 && sizeof(USC_Char) == 2);
static_assert(sizeof(USC_Bool) == 4 && sizeof(bool) == 1 && sizeof(float) == 4);
static_assert(sizeof(USC_DeviceInfo) == 8 && sizeof(USC_MouseStatic) == 8);
static_assert(sizeof(USC_Reactive) == 8 && sizeof(USC_MouseReactive) == 12);
static_assert(sizeof(USC_GenericReactive) == (sizeof(void*) == 8 ? 24 : 16));
static_assert(offsetof(USC_GenericReactive, duration) == sizeof(size_t) + 4);
static_assert(USC_KEYBOARD_REACTIVE == 3 && USC_KEYPAD_REACTIVE == 3 &&
              USC_MOUSE_REACTIVE == 4 && USC_GENERIC_REACTIVE == 5);
static_assert(sizeof(USC_KeyboardKeys) == 1056 && sizeof(USC_KeyboardExtended) == 1296);
static_assert(sizeof(USC_GenericStatic) == (sizeof(void*) == 8 ? 16 : 12));
static_assert(sizeof(USC_GenericCustom) == (sizeof(void*) == 8 ? 3616 : 3608));

namespace {
namespace fs = std::filesystem;
constexpr USC_Guid desktop{0xeb96ab11, 0xe327, 0x4bc0, {0xb3, 0xe3, 0x86, 0x2b, 0xbb, 0x96, 0x3b, 0x5d}};
constexpr USC_Guid huntsman{0xf85e7473, 0x8f03, 0x45b6, {0xa1, 0x6e, 0xce, 0x26, 0xcb, 0x8d, 0x24, 0x41}};
constexpr USC_Guid chromabox{0xbb2e9c9b, 0xb0d2, 0x461a, {0xba, 0x52, 0x23, 0x0b, 0x5d, 0x6c, 0x36, 0x09}};

void check(bool ok, const char* expression, int line) {
    if (!ok) {
        std::fprintf(stderr, "Line %d failed: %s\n", line, expression);
        std::exit(1);
    }
}

void status(USC_Result received, USC_Result expected, const char* expression, int line) {
    if (received != expected)
        std::fprintf(stderr, "Expected %d, got %d\n", static_cast<int>(expected), static_cast<int>(received));
    check(received == expected, expression, line);
}

#define CHECK(test) check((test), #test, __LINE__)
#define EXPECT(call, result) status((call), (result), #call, __LINE__)
#define OK(call) EXPECT((call), USC_SUCCESS)

#ifdef _WIN32
using Module = HMODULE;
constexpr auto test_library = "chroma-test.dll";
Module load(const fs::path& path) { return LoadLibraryExW(path.c_str(), nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32); }
bool unload(Module module) { return FreeLibrary(module) != 0; }
bool loaded(const fs::path& path) { return GetModuleHandleW(path.c_str()) != nullptr; }
auto symbol(Module module, const char* name) { return GetProcAddress(module, name); }
#else
using Module = void*;
#ifdef __APPLE__
constexpr auto test_library = "libchroma-test.dylib";
#else
constexpr auto test_library = "libchroma-test.so";
#endif
Module load(const fs::path& path) { return dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL); }
bool unload(Module module) { return dlclose(module) == 0; }
bool loaded(const fs::path& path) {
    auto handle = dlopen(path.c_str(), RTLD_NOLOAD | RTLD_NOW | RTLD_LOCAL);
    if (handle) unload(handle);
    return handle != nullptr;
}
auto symbol(Module module, const char* name) { return dlsym(module, name); }
bool operator==(USC_Guid a, USC_Guid b) { return std::memcmp(&a, &b, sizeof a) == 0; }
#endif

struct Api {
    fs::path path;
    Module library;

    template<class T>
    T entry(const char* name) {
        CHECK(library != nullptr);
        auto pointer = symbol(library, name);
        CHECK(pointer != nullptr);
        return std::bit_cast<T>(pointer);
    }

#define ENTRY(name) decltype(&::name) name = entry<decltype(&::name)>(#name)
    ENTRY(PluginCopyAllKeys);
    ENTRY(PluginCopyAllKeysName);
    ENTRY(PluginCopyNonZeroAllKeys);
    ENTRY(PluginCopyNonZeroAllKeysName);
    ENTRY(PluginCopyNonZeroAllKeysOffset);
    ENTRY(PluginCopyNonZeroAllKeysOffsetName);
    ENTRY(PluginCopyNonZeroAllKeysAllFrames);
    ENTRY(PluginCopyNonZeroAllKeysAllFramesName);
    ENTRY(PluginCopyNonZeroAllKeysAllFramesOffset);
    ENTRY(PluginCopyNonZeroAllKeysAllFramesOffsetName);
    ENTRY(PluginCopyZeroAllKeys);
    ENTRY(PluginCopyZeroAllKeysName);
    ENTRY(PluginCopyZeroAllKeysOffset);
    ENTRY(PluginCopyZeroAllKeysOffsetName);
    ENTRY(PluginCopyZeroAllKeysAllFrames);
    ENTRY(PluginCopyZeroAllKeysAllFramesName);
    ENTRY(PluginCopyZeroAllKeysAllFramesOffset);
    ENTRY(PluginCopyZeroAllKeysAllFramesOffsetName);
    ENTRY(PluginCopyNonZeroTargetAllKeys);
    ENTRY(PluginCopyNonZeroTargetAllKeysName);
    ENTRY(PluginCopyNonZeroTargetAllKeysOffset);
    ENTRY(PluginCopyNonZeroTargetAllKeysOffsetName);
    ENTRY(PluginCopyNonZeroTargetAllKeysAllFrames);
    ENTRY(PluginCopyNonZeroTargetAllKeysAllFramesName);
    ENTRY(PluginCopyNonZeroTargetAllKeysAllFramesOffset);
    ENTRY(PluginCopyNonZeroTargetAllKeysAllFramesOffsetName);
    ENTRY(PluginCopyZeroTargetAllKeys);
    ENTRY(PluginCopyZeroTargetAllKeysName);
    ENTRY(PluginCopyZeroTargetAllKeysAllFrames);
    ENTRY(PluginCopyZeroTargetAllKeysAllFramesName);
    ENTRY(PluginCopyNonZeroTargetZeroAllKeysAllFrames);
    ENTRY(PluginCopyNonZeroTargetZeroAllKeysAllFramesName);
    ENTRY(PluginAddNonZeroAllKeys);
    ENTRY(PluginAddNonZeroAllKeysName);
    ENTRY(PluginAddNonZeroAllKeysOffset);
    ENTRY(PluginAddNonZeroAllKeysOffsetName);
    ENTRY(PluginAddNonZeroAllKeysAllFrames);
    ENTRY(PluginAddNonZeroAllKeysAllFramesName);
    ENTRY(PluginAddNonZeroAllKeysAllFramesOffset);
    ENTRY(PluginAddNonZeroAllKeysAllFramesOffsetName);
    ENTRY(PluginAddNonZeroTargetAllKeysOffset);
    ENTRY(PluginAddNonZeroTargetAllKeysOffsetName);
    ENTRY(PluginAddNonZeroTargetAllKeysAllFrames);
    ENTRY(PluginAddNonZeroTargetAllKeysAllFramesName);
    ENTRY(PluginAddNonZeroTargetAllKeysAllFramesOffset);
    ENTRY(PluginAddNonZeroTargetAllKeysAllFramesOffsetName);
    ENTRY(PluginSubtractNonZeroAllKeys);
    ENTRY(PluginSubtractNonZeroAllKeysName);
    ENTRY(PluginSubtractNonZeroAllKeysOffset);
    ENTRY(PluginSubtractNonZeroAllKeysOffsetName);
    ENTRY(PluginSubtractNonZeroAllKeysAllFrames);
    ENTRY(PluginSubtractNonZeroAllKeysAllFramesName);
    ENTRY(PluginSubtractNonZeroAllKeysAllFramesOffset);
    ENTRY(PluginSubtractNonZeroAllKeysAllFramesOffsetName);
    ENTRY(PluginSubtractNonZeroTargetAllKeysOffset);
    ENTRY(PluginSubtractNonZeroTargetAllKeysOffsetName);
    ENTRY(PluginSubtractNonZeroTargetAllKeysAllFrames);
    ENTRY(PluginSubtractNonZeroTargetAllKeysAllFramesName);
    ENTRY(PluginSubtractNonZeroTargetAllKeysAllFramesOffset);
    ENTRY(PluginSubtractNonZeroTargetAllKeysAllFramesOffsetName);
    ENTRY(PluginCopyKeyColor);
    ENTRY(PluginCopyKeyColorName);
    ENTRY(PluginCopyKeyColorOffset);
    ENTRY(PluginCopyKeyColorAllFrames);
    ENTRY(PluginCopyKeyColorAllFramesName);
    ENTRY(PluginCopyKeyColorAllFramesOffset);
    ENTRY(PluginCopyKeyColorAllFramesOffsetName);
    ENTRY(PluginCopyNonZeroKeyColor);
    ENTRY(PluginCopyNonZeroKeyColorName);
    ENTRY(PluginCopyZeroKeyColor);
    ENTRY(PluginCopyZeroKeyColorName);
    ENTRY(PluginCopyKeysColor);
    ENTRY(PluginCopyKeysColorName);
    ENTRY(PluginCopyKeysColorOffset);
    ENTRY(PluginCopyKeysColorOffsetName);
    ENTRY(PluginCopyKeysColorAllFrames);
    ENTRY(PluginCopyKeysColorAllFramesName);
    ENTRY(Init);
    ENTRY(InitSDK);
    ENTRY(UnInit);
    ENTRY(IsActive);
    ENTRY(IsConnected);
    ENTRY(SetEventName);
    ENTRY(CreateEffect);
    ENTRY(CreateKeyboardEffect);
    ENTRY(CreateMouseEffect);
    ENTRY(CreateMousepadEffect);
    ENTRY(CreateHeadsetEffect);
    ENTRY(CreateKeypadEffect);
    ENTRY(CreateChromaLinkEffect);
    ENTRY(SetEffect);
    ENTRY(DeleteEffect);
    ENTRY(QueryDevice);
    ENTRY(RegisterEventNotification);
    ENTRY(UnregisterEventNotification);
    ENTRY(PluginSetLogDelegate);
    ENTRY(PluginUseForwardChromaEvents);
    ENTRY(PluginCoreInit);
    ENTRY(PluginCoreInitSDK);
    ENTRY(PluginCoreUnInit);
    ENTRY(PluginCoreIsActive);
    ENTRY(PluginCoreIsConnected);
    ENTRY(PluginCoreSetEventName);
    ENTRY(PluginCoreQueryDevice);
    ENTRY(PluginCoreCreateEffect);
    ENTRY(PluginCoreCreateKeyboardEffect);
    ENTRY(PluginCoreCreateMouseEffect);
    ENTRY(PluginCoreCreateHeadsetEffect);
    ENTRY(PluginCoreCreateMousepadEffect);
    ENTRY(PluginCoreCreateKeypadEffect);
    ENTRY(PluginCoreCreateChromaLinkEffect);
    ENTRY(PluginCoreSetEffect);
    ENTRY(PluginCoreDeleteEffect);
    ENTRY(PluginInit);
    ENTRY(PluginInitSDK);
    ENTRY(PluginUninit);
    ENTRY(PluginGetLibraryLoadedState);
    ENTRY(PluginGetLibraryLoadedStateD);
    ENTRY(PluginIsInitialized);
    ENTRY(PluginIsPlatformSupported);
    ENTRY(PluginGetRGB);
    ENTRY(PluginAddNonZeroAllKeysAllFramesNameD);
    ENTRY(PluginAddNonZeroAllKeysAllFramesOffsetNameD);
    ENTRY(PluginAddNonZeroAllKeysOffsetNameD);
    ENTRY(PluginAddNonZeroTargetAllKeysAllFramesNameD);
    ENTRY(PluginAddNonZeroTargetAllKeysAllFramesOffsetNameD);
    ENTRY(PluginAddNonZeroTargetAllKeysOffsetNameD);
    ENTRY(PluginAppendAllFramesNameD);
    ENTRY(PluginCloseAnimationD);
    ENTRY(PluginCloseAnimationNameD);
    ENTRY(PluginCloseCompositeD);
    ENTRY(PluginCopyAnimationNameD);
    ENTRY(PluginCopyBlueChannelAllFramesNameD);
    ENTRY(PluginCopyGreenChannelAllFramesNameD);
    ENTRY(PluginCopyKeyColorAllFramesNameD);
    ENTRY(PluginCopyKeyColorAllFramesOffsetNameD);
    ENTRY(PluginCopyKeyColorNameD);
    ENTRY(PluginCopyNonZeroAllKeysAllFramesNameD);
    ENTRY(PluginCopyNonZeroAllKeysAllFramesOffsetNameD);
    ENTRY(PluginCopyNonZeroAllKeysNameD);
    ENTRY(PluginCopyNonZeroAllKeysOffsetNameD);
    ENTRY(PluginCopyNonZeroKeyColorNameD);
    ENTRY(PluginCopyNonZeroTargetAllKeysAllFramesNameD);
    ENTRY(PluginCopyNonZeroTargetAllKeysAllFramesOffsetNameD);
    ENTRY(PluginCopyNonZeroTargetAllKeysNameD);
    ENTRY(PluginCopyNonZeroTargetAllKeysOffsetNameD);
    ENTRY(PluginCopyNonZeroTargetZeroAllKeysAllFramesNameD);
    ENTRY(PluginCopyRedChannelAllFramesNameD);
    ENTRY(PluginCopyZeroAllKeysAllFramesNameD);
    ENTRY(PluginCopyZeroAllKeysAllFramesOffsetNameD);
    ENTRY(PluginCopyZeroKeyColorNameD);
    ENTRY(PluginCopyZeroTargetAllKeysAllFramesNameD);
    ENTRY(PluginDuplicateFirstFrameNameD);
    ENTRY(PluginDuplicateFramesNameD);
    ENTRY(PluginDuplicateMirrorFramesNameD);
    ENTRY(PluginFadeEndFramesNameD);
    ENTRY(PluginFadeStartFramesNameD);
    ENTRY(PluginFillColorAllFramesNameD);
    ENTRY(PluginFillColorAllFramesRGBNameD);
    ENTRY(PluginFillColorNameD);
    ENTRY(PluginFillColorRGBNameD);
    ENTRY(PluginFillNonZeroColorAllFramesNameD);
    ENTRY(PluginFillNonZeroColorAllFramesRGBNameD);
    ENTRY(PluginFillNonZeroColorNameD);
    ENTRY(PluginFillNonZeroColorRGBNameD);
    ENTRY(PluginFillRandomColorsAllFramesNameD);
    ENTRY(PluginFillRandomColorsBlackAndWhiteAllFramesNameD);
    ENTRY(PluginFillRandomColorsBlackAndWhiteNameD);
    ENTRY(PluginFillRandomColorsNameD);
    ENTRY(PluginFillThresholdColorsAllFramesNameD);
    ENTRY(PluginFillThresholdColorsAllFramesRGBNameD);
    ENTRY(PluginFillThresholdColorsMinMaxAllFramesRGBNameD);
    ENTRY(PluginFillThresholdColorsMinMaxRGBNameD);
    ENTRY(PluginFillThresholdColorsNameD);
    ENTRY(PluginFillThresholdColorsRGBNameD);
    ENTRY(PluginFillThresholdRGBColorsAllFramesRGBNameD);
    ENTRY(PluginFillThresholdRGBColorsRGBNameD);
    ENTRY(PluginFillZeroColorAllFramesNameD);
    ENTRY(PluginFillZeroColorAllFramesRGBNameD);
    ENTRY(PluginFillZeroColorNameD);
    ENTRY(PluginFillZeroColorRGBNameD);
    ENTRY(PluginGet1DColorNameD);
    ENTRY(PluginGet2DColorNameD);
    ENTRY(PluginGetAnimationD);
    ENTRY(PluginGetCurrentFrameNameD);
    ENTRY(PluginGetDeviceNameD);
    ENTRY(PluginGetDeviceTypeNameD);
    ENTRY(PluginGetFrameCountNameD);
    ENTRY(PluginGetKeyColorD);
    ENTRY(PluginGetMaxColumnD);
    ENTRY(PluginGetMaxLedsD);
    ENTRY(PluginGetMaxRowD);
    ENTRY(PluginGetRGBD);
    ENTRY(PluginHasAnimationLoopNameD);
    ENTRY(PluginInitD);
    ENTRY(PluginInsertDelayNameD);
    ENTRY(PluginInsertFrameNameD);
    ENTRY(PluginInvertColorsAllFramesNameD);
    ENTRY(PluginInvertColorsNameD);
    ENTRY(PluginIsAnimationPausedNameD);
    ENTRY(PluginIsInitializedD);
    ENTRY(PluginIsPlatformSupportedD);
    ENTRY(PluginIsPlayingD);
    ENTRY(PluginIsPlayingNameD);
    ENTRY(PluginIsPlayingTypeD);
    ENTRY(PluginLoadAnimationD);
    ENTRY(PluginMakeBlankFramesNameD);
    ENTRY(PluginMakeBlankFramesRandomBlackAndWhiteNameD);
    ENTRY(PluginMakeBlankFramesRandomNameD);
    ENTRY(PluginMakeBlankFramesRGBNameD);
    ENTRY(PluginMultiplyColorLerpAllFramesNameD);
    ENTRY(PluginMultiplyIntensityAllFramesNameD);
    ENTRY(PluginMultiplyIntensityAllFramesRGBNameD);
    ENTRY(PluginMultiplyIntensityColorAllFramesNameD);
    ENTRY(PluginMultiplyIntensityColorNameD);
    ENTRY(PluginMultiplyIntensityNameD);
    ENTRY(PluginMultiplyIntensityRGBNameD);
    ENTRY(PluginMultiplyNonZeroTargetColorLerpAllFramesNameD);
    ENTRY(PluginMultiplyNonZeroTargetColorLerpAllFramesRGBNameD);
    ENTRY(PluginMultiplyTargetColorLerpAllFramesNameD);
    ENTRY(PluginMultiplyTargetColorLerpAllFramesRGBNameD);
    ENTRY(PluginOffsetColorsAllFramesNameD);
    ENTRY(PluginOffsetColorsNameD);
    ENTRY(PluginOffsetNonZeroColorsAllFramesNameD);
    ENTRY(PluginOffsetNonZeroColorsNameD);
    ENTRY(PluginOpenAnimationD);
    ENTRY(PluginOverrideFrameDurationD);
    ENTRY(PluginPauseAnimationNameD);
    ENTRY(PluginPlayAnimationD);
    ENTRY(PluginPlayAnimationFrameNameD);
    ENTRY(PluginPlayAnimationNameD);
    ENTRY(PluginPlayCompositeD);
    ENTRY(PluginPreviewFrameD);
    ENTRY(PluginReduceFramesNameD);
    ENTRY(PluginResumeAnimationNameD);
    ENTRY(PluginReverseAllFramesNameD);
    ENTRY(PluginSet1DColorNameD);
    ENTRY(PluginSet2DColorNameD);
    ENTRY(PluginSetChromaCustomColorAllFramesNameD);
    ENTRY(PluginSetChromaCustomFlagNameD);
    ENTRY(PluginSetCurrentFrameNameD);
    ENTRY(PluginSetKeyColorAllFramesNameD);
    ENTRY(PluginSetKeyColorAllFramesRGBNameD);
    ENTRY(PluginSetKeyColorNameD);
    ENTRY(PluginSetKeyColorRGBNameD);
    ENTRY(PluginSetKeyNonZeroColorNameD);
    ENTRY(PluginSetKeyNonZeroColorRGBNameD);
    ENTRY(PluginSetKeyZeroColorNameD);
    ENTRY(PluginSetKeyZeroColorRGBNameD);
    ENTRY(PluginStaticColorD);
    ENTRY(PluginStopAnimationD);
    ENTRY(PluginStopAnimationNameD);
    ENTRY(PluginStopAnimationTypeD);
    ENTRY(PluginStopCompositeD);
    ENTRY(PluginSubtractNonZeroAllKeysAllFramesNameD);
    ENTRY(PluginSubtractNonZeroAllKeysAllFramesOffsetNameD);
    ENTRY(PluginSubtractNonZeroAllKeysOffsetNameD);
    ENTRY(PluginSubtractNonZeroTargetAllKeysAllFramesNameD);
    ENTRY(PluginSubtractNonZeroTargetAllKeysAllFramesOffsetNameD);
    ENTRY(PluginSubtractNonZeroTargetAllKeysOffsetNameD);
    ENTRY(PluginSubtractThresholdColorsMinMaxAllFramesRGBNameD);
    ENTRY(PluginSubtractThresholdColorsMinMaxRGBNameD);
    ENTRY(PluginTrimEndFramesNameD);
    ENTRY(PluginTrimFrameNameD);
    ENTRY(PluginTrimStartFramesNameD);
    ENTRY(PluginUninitD);
    ENTRY(PluginUnloadAnimationD);
    ENTRY(PluginAddColor);
    ENTRY(PluginCopyBlueChannelAllFrames);
    ENTRY(PluginCopyBlueChannelAllFramesName);
    ENTRY(PluginCopyGreenChannelAllFrames);
    ENTRY(PluginCopyGreenChannelAllFramesName);
    ENTRY(PluginCopyRedChannelAllFrames);
    ENTRY(PluginCopyRedChannelAllFramesName);
    ENTRY(PluginFillColorAllFramesRGB);
    ENTRY(PluginFillColorAllFramesRGBName);
    ENTRY(PluginFillColorRGB);
    ENTRY(PluginFillColorRGBName);
    ENTRY(PluginFillNonZeroColor);
    ENTRY(PluginFillNonZeroColorAllFrames);
    ENTRY(PluginFillNonZeroColorAllFramesName);
    ENTRY(PluginFillNonZeroColorAllFramesRGB);
    ENTRY(PluginFillNonZeroColorAllFramesRGBName);
    ENTRY(PluginFillNonZeroColorName);
    ENTRY(PluginFillNonZeroColorRGB);
    ENTRY(PluginFillNonZeroColorRGBName);
    ENTRY(PluginFillRandomColors);
    ENTRY(PluginFillRandomColorsAllFrames);
    ENTRY(PluginFillRandomColorsAllFramesName);
    ENTRY(PluginFillRandomColorsBlackAndWhite);
    ENTRY(PluginFillRandomColorsBlackAndWhiteAllFrames);
    ENTRY(PluginFillRandomColorsBlackAndWhiteAllFramesName);
    ENTRY(PluginFillRandomColorsBlackAndWhiteName);
    ENTRY(PluginFillRandomColorsName);
    ENTRY(PluginFillThresholdColors);
    ENTRY(PluginFillThresholdColorsAllFrames);
    ENTRY(PluginFillThresholdColorsAllFramesName);
    ENTRY(PluginFillThresholdColorsAllFramesRGB);
    ENTRY(PluginFillThresholdColorsAllFramesRGBName);
    ENTRY(PluginFillThresholdColorsMinMaxAllFramesRGB);
    ENTRY(PluginFillThresholdColorsMinMaxAllFramesRGBName);
    ENTRY(PluginFillThresholdColorsMinMaxRGB);
    ENTRY(PluginFillThresholdColorsMinMaxRGBName);
    ENTRY(PluginFillThresholdColorsName);
    ENTRY(PluginFillThresholdColorsRGB);
    ENTRY(PluginFillThresholdColorsRGBName);
    ENTRY(PluginFillThresholdRGBColorsAllFramesRGB);
    ENTRY(PluginFillThresholdRGBColorsAllFramesRGBName);
    ENTRY(PluginFillThresholdRGBColorsRGB);
    ENTRY(PluginFillThresholdRGBColorsRGBName);
    ENTRY(PluginFillZeroColor);
    ENTRY(PluginFillZeroColorAllFrames);
    ENTRY(PluginFillZeroColorAllFramesName);
    ENTRY(PluginFillZeroColorAllFramesRGB);
    ENTRY(PluginFillZeroColorAllFramesRGBName);
    ENTRY(PluginFillZeroColorName);
    ENTRY(PluginFillZeroColorRGB);
    ENTRY(PluginFillZeroColorRGBName);
    ENTRY(PluginInvertColors);
    ENTRY(PluginInvertColorsAllFrames);
    ENTRY(PluginInvertColorsAllFramesName);
    ENTRY(PluginInvertColorsName);
    ENTRY(PluginLerp);
    ENTRY(PluginLerpColor);
    ENTRY(PluginMakeBlankFramesRandom);
    ENTRY(PluginMakeBlankFramesRandomBlackAndWhite);
    ENTRY(PluginMakeBlankFramesRandomBlackAndWhiteName);
    ENTRY(PluginMakeBlankFramesRandomName);
    ENTRY(PluginMakeBlankFramesRGB);
    ENTRY(PluginMakeBlankFramesRGBName);
    ENTRY(PluginMultiplyColorLerpAllFrames);
    ENTRY(PluginMultiplyColorLerpAllFramesName);
    ENTRY(PluginMultiplyIntensity);
    ENTRY(PluginMultiplyIntensityAllFrames);
    ENTRY(PluginMultiplyIntensityAllFramesName);
    ENTRY(PluginMultiplyIntensityAllFramesRGB);
    ENTRY(PluginMultiplyIntensityAllFramesRGBName);
    ENTRY(PluginMultiplyIntensityColor);
    ENTRY(PluginMultiplyIntensityColorAllFrames);
    ENTRY(PluginMultiplyIntensityColorAllFramesName);
    ENTRY(PluginMultiplyIntensityColorName);
    ENTRY(PluginMultiplyIntensityName);
    ENTRY(PluginMultiplyIntensityRGB);
    ENTRY(PluginMultiplyIntensityRGBName);
    ENTRY(PluginMultiplyNonZeroTargetColorLerp);
    ENTRY(PluginMultiplyNonZeroTargetColorLerpAllFrames);
    ENTRY(PluginMultiplyNonZeroTargetColorLerpAllFramesName);
    ENTRY(PluginMultiplyNonZeroTargetColorLerpAllFramesRGB);
    ENTRY(PluginMultiplyNonZeroTargetColorLerpAllFramesRGBName);
    ENTRY(PluginMultiplyTargetColorLerp);
    ENTRY(PluginMultiplyTargetColorLerpAllFrames);
    ENTRY(PluginMultiplyTargetColorLerpAllFramesName);
    ENTRY(PluginMultiplyTargetColorLerpAllFramesRGB);
    ENTRY(PluginMultiplyTargetColorLerpAllFramesRGBName);
    ENTRY(PluginMultiplyTargetColorLerpName);
    ENTRY(PluginOffsetColors);
    ENTRY(PluginOffsetColorsAllFrames);
    ENTRY(PluginOffsetColorsAllFramesName);
    ENTRY(PluginOffsetColorsName);
    ENTRY(PluginOffsetNonZeroColors);
    ENTRY(PluginOffsetNonZeroColorsAllFrames);
    ENTRY(PluginOffsetNonZeroColorsAllFramesName);
    ENTRY(PluginOffsetNonZeroColorsName);
    ENTRY(PluginSetChromaCustomColorAllFrames);
    ENTRY(PluginSetChromaCustomColorAllFramesName);
    ENTRY(PluginSetChromaCustomFlag);
    ENTRY(PluginSetChromaCustomFlagName);
    ENTRY(PluginSetCustomColorFlag2D);
    ENTRY(PluginSetKeyColorAllFramesRGB);
    ENTRY(PluginSetKeyColorAllFramesRGBName);
    ENTRY(PluginSetKeyColorRGB);
    ENTRY(PluginSetKeyColorRGBName);
    ENTRY(PluginSetKeyNonZeroColor);
    ENTRY(PluginSetKeyNonZeroColorName);
    ENTRY(PluginSetKeyNonZeroColorRGB);
    ENTRY(PluginSetKeyNonZeroColorRGBName);
    ENTRY(PluginSetKeyRowColumnColorName);
    ENTRY(PluginSetKeysColorAllFramesRGB);
    ENTRY(PluginSetKeysColorAllFramesRGBName);
    ENTRY(PluginSetKeysColorRGB);
    ENTRY(PluginSetKeysColorRGBName);
    ENTRY(PluginSetKeysNonZeroColor);
    ENTRY(PluginSetKeysNonZeroColorAllFrames);
    ENTRY(PluginSetKeysNonZeroColorAllFramesName);
    ENTRY(PluginSetKeysNonZeroColorName);
    ENTRY(PluginSetKeysNonZeroColorRGB);
    ENTRY(PluginSetKeysNonZeroColorRGBName);
    ENTRY(PluginSetKeysZeroColor);
    ENTRY(PluginSetKeysZeroColorAllFrames);
    ENTRY(PluginSetKeysZeroColorAllFramesName);
    ENTRY(PluginSetKeysZeroColorAllFramesRGB);
    ENTRY(PluginSetKeysZeroColorAllFramesRGBName);
    ENTRY(PluginSetKeysZeroColorName);
    ENTRY(PluginSetKeysZeroColorRGB);
    ENTRY(PluginSetKeysZeroColorRGBName);
    ENTRY(PluginSetKeyZeroColor);
    ENTRY(PluginSetKeyZeroColorName);
    ENTRY(PluginSetKeyZeroColorRGB);
    ENTRY(PluginSetKeyZeroColorRGBName);
    ENTRY(PluginSubtractColor);
    ENTRY(PluginSubtractThresholdColorsMinMaxAllFramesRGB);
    ENTRY(PluginSubtractThresholdColorsMinMaxAllFramesRGBName);
    ENTRY(PluginSubtractThresholdColorsMinMaxRGB);
    ENTRY(PluginSubtractThresholdColorsMinMaxRGBName);
    ENTRY(PluginGetMaxLeds);
    ENTRY(PluginGetMaxRow);
    ENTRY(PluginGetMaxColumn);
    ENTRY(PluginSetEffectCustom1D);
    ENTRY(PluginSetEffectCustom2D);
    ENTRY(PluginSetEffectKeyboardCustom2D);
    ENTRY(PluginCreateEffect);
    ENTRY(PluginSetEffect);
    ENTRY(PluginDeleteEffect);
    ENTRY(PluginSetStaticColor);
    ENTRY(PluginSetStaticColorAll);
    ENTRY(PluginStaticColor);
    ENTRY(PluginStaticColorAll);
    ENTRY(PluginClearAnimationType);
    ENTRY(PluginClearAll);
    ENTRY(PluginOpenAnimation);
    ENTRY(PluginOpenEditorDialog);
    ENTRY(PluginOpenEditorDialogD);
    ENTRY(PluginOpenEditorDialogAndPlay);
    ENTRY(PluginOpenEditorDialogAndPlayD);
    ENTRY(PluginIsDialogOpen);
    ENTRY(PluginIsDialogOpenD);
    ENTRY(USC_OpenAnimationBytes);
    ENTRY(PluginGetAnimation);
    ENTRY(PluginGetAnimationName);
    ENTRY(PluginCloseAnimationName);
    ENTRY(PluginGetDeviceTypeName);
    ENTRY(PluginGetDeviceName);
    ENTRY(PluginGetFrameCountName);
    ENTRY(PluginGetFrameDurationName);
    ENTRY(PluginGetTotalDurationName);
    ENTRY(PluginGetCurrentFrameName);
    ENTRY(PluginSetCurrentFrameName);
    ENTRY(PluginGetFrameName);
    ENTRY(PluginLoadAnimationName);
    ENTRY(PluginUnloadAnimationName);
    ENTRY(PluginPlayAnimationName);
    ENTRY(PluginPlayAnimationFrameName);
    ENTRY(PluginPreviewFrameName);
    ENTRY(PluginOverrideFrameDurationName);
    ENTRY(PluginIsPlayingName);
    ENTRY(PluginHasAnimationLoopName);
    ENTRY(PluginIsAnimationPausedName);
    ENTRY(PluginPauseAnimationName);
    ENTRY(PluginResumeAnimationName);
    ENTRY(PluginStopAnimationName);
    ENTRY(PluginLoadComposite);
    ENTRY(PluginPlayComposite);
    ENTRY(PluginStopComposite);
    ENTRY(PluginUnloadComposite);
    ENTRY(PluginCloseComposite);
    ENTRY(PluginSetIdleAnimation);
    ENTRY(PluginSetIdleAnimationName);
    ENTRY(PluginUseIdleAnimation);
    ENTRY(PluginUseIdleAnimations);
    ENTRY(PluginCreateAnimation);
    ENTRY(PluginSaveAnimation);
    ENTRY(PluginSaveAnimationName);
    ENTRY(PluginCreateAnimationInMemory);
    ENTRY(PluginCloseAnimation);
    ENTRY(PluginCloseAll);
    ENTRY(PluginResetAnimation);
    ENTRY(PluginGetAnimationCount);
    ENTRY(PluginGetAnimationId);
    ENTRY(PluginGetDeviceType);
    ENTRY(PluginGetDevice);
    ENTRY(PluginSetDevice);
    ENTRY(PluginGetFrameCount);
    ENTRY(PluginGetFrameDuration);
    ENTRY(PluginGetTotalDuration);
    ENTRY(PluginGetCurrentFrame);
    ENTRY(PluginSetCurrentFrame);
    ENTRY(PluginAddFrame);
    ENTRY(PluginUpdateFrame);
    ENTRY(PluginGetFrame);
    ENTRY(PluginLoadAnimation);
    ENTRY(PluginUsePreloading);
    ENTRY(PluginUsePreloadingName);
    ENTRY(PluginUnloadAnimation);
    ENTRY(PluginPlayAnimation);
    ENTRY(PluginPlayAnimationLoop);
    ENTRY(PluginPlayAnimationFrame);
    ENTRY(PluginIsPlaying);
    ENTRY(PluginIsPlayingType);
    ENTRY(PluginHasAnimationLoop);
    ENTRY(PluginIsAnimationPaused);
    ENTRY(PluginPauseAnimation);
    ENTRY(PluginResumeAnimation);
    ENTRY(PluginStopAnimation);
    ENTRY(PluginStopAnimationType);
    ENTRY(PluginStopAll);
    ENTRY(PluginGetPlayingAnimationCount);
    ENTRY(PluginGetPlayingAnimationId);
    ENTRY(PluginPreviewFrame);
    ENTRY(PluginOverrideFrameDuration);
    ENTRY(PluginGet1DColor);
    ENTRY(PluginGet2DColor);
    ENTRY(PluginSet1DColor);
    ENTRY(PluginSet2DColor);
    ENTRY(PluginGetKeyColor);
    ENTRY(PluginSetKeyColor);
    ENTRY(PluginSetKeysColor);
    ENTRY(PluginSetKeyColorAllFrames);
    ENTRY(PluginSetKeysColorAllFrames);
    ENTRY(PluginCopyAnimation);
    ENTRY(PluginCopyAnimationName);
    ENTRY(PluginMakeBlankFrames);
    ENTRY(PluginMakeBlankFramesName);
    ENTRY(PluginInsertFrame);
    ENTRY(PluginInsertFrameName);
    ENTRY(PluginTrimFrame);
    ENTRY(PluginTrimFrameName);
    ENTRY(PluginAppendAllFrames);
    ENTRY(PluginAppendAllFramesName);
    ENTRY(PluginFillColor);
    ENTRY(PluginFillColorName);
    ENTRY(PluginFillColorAllFrames);
    ENTRY(PluginFillColorAllFramesName);
    ENTRY(PluginUpdateFrameName);
    ENTRY(PluginGet1DColorName);
    ENTRY(PluginGet2DColorName);
    ENTRY(PluginSet1DColorName);
    ENTRY(PluginSet2DColorName);
    ENTRY(PluginGetKeyColorName);
    ENTRY(PluginSetKeyColorName);
    ENTRY(PluginSetKeysColorName);
    ENTRY(PluginSetKeyColorAllFramesName);
    ENTRY(PluginSetKeysColorAllFramesName);
    ENTRY(PluginDuplicateFirstFrame);
    ENTRY(PluginDuplicateFirstFrameName);
    ENTRY(PluginDuplicateFrames);
    ENTRY(PluginDuplicateFramesName);
    ENTRY(PluginDuplicateMirrorFrames);
    ENTRY(PluginDuplicateMirrorFramesName);
    ENTRY(PluginInsertDelay);
    ENTRY(PluginInsertDelayName);
    ENTRY(PluginReduceFrames);
    ENTRY(PluginReduceFramesName);
    ENTRY(PluginTrimStartFrames);
    ENTRY(PluginTrimStartFramesName);
    ENTRY(PluginTrimEndFrames);
    ENTRY(PluginTrimEndFramesName);
    ENTRY(PluginReverse);
    ENTRY(PluginReverseAllFrames);
    ENTRY(PluginReverseAllFramesName);
    ENTRY(PluginMirrorHorizontally);
    ENTRY(PluginMirrorVertically);
    ENTRY(PluginFadeStartFrames);
    ENTRY(PluginFadeStartFramesName);
    ENTRY(PluginFadeEndFrames);
    ENTRY(PluginFadeEndFramesName);
#undef ENTRY

    explicit Api(fs::path file, uint16_t port = 0)
        : path(std::move(file)), library(load(path)) {
        EXPECT(UnInit(), 5023);
        EXPECT(PluginUninit(), -1);
        EXPECT(PluginCoreUnInit(), 5023);
        USC_DeviceInfo info{};
        EXPECT(QueryDevice(huntsman, &info), 5023);
        EXPECT(PluginCoreQueryDevice(huntsman, &info), 5023);
        EXPECT(CreateKeyboardEffect(0, nullptr, nullptr), 5023);
        EXPECT(SetEffect(desktop), 5023);
        EXPECT(PluginGetLibraryLoadedState(), USC_NOT_VALID_STATE);
        CHECK(PluginGetLibraryLoadedStateD() == static_cast<double>(USC_NOT_VALID_STATE));
        CHECK(!PluginIsInitialized());
        CHECK(PluginIsPlatformSupported());
        CHECK(PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK) == -1);
        EXPECT(PluginCoreSetEventName(USC_TEXT("@Idle_Red")), 5023);
        EXPECT(SetEventName(USC_TEXT("")), USC_NOT_VALID_STATE);
        if (port) {
            auto configure = entry<USC_Result(USC_CALL*)(uint16_t)>("SetTestPort");
            EXPECT(configure(54235), 87);
            OK(configure(port));
        } else {
            CHECK(!symbol(library, "SetTestPort"));
            CHECK(!symbol(library, "GetTestPreparedFrames"));
        }
    }

    ~Api() {
        CHECK(unload(library));
#ifndef __APPLE__
        CHECK(!loaded(path));
#endif
    }
};

// Caller-supplied bindings need only their own entry points. Check against
// both the production module (no registration) and a private test listener.
void subset(Module library, bool online) {
    using namespace unsynapsed::chroma;
    const auto all = Bindings::load([library](const char* name) {
        return symbol(library, name);
    });
    for (auto profile : Bindings::profiles) {
        const auto capability = all.check(profile);
#ifndef _WIN32
        if (profile == Profile::notifications) {
            CHECK(capability.state == Availability::unsupported_platform);
            CHECK(!capability && !capability.missing);
            continue;
        }
#endif
        CHECK(capability && !capability.missing);
    }
    // A game that only sends event names can initialize with three
    // symbols. It must decline frames and never call a partial table.
    const auto events = Bindings::load([library](const char* name) {
        const std::string_view entry(name);
        return entry == "PluginCoreInitSDK" || entry == "PluginCoreSetEventName"
            || entry == "PluginCoreUnInit" ? symbol(library, name) : nullptr;
    });
    CHECK(events.check(Profile::plugin_events) && !events.check(Profile::events));
    CHECK(!events.check(Profile::plugin_classes));
    CHECK(std::string_view(events.check(Profile::plugin_classes).missing) == "PluginCoreCreateKeyboardEffect");
    const auto no_bytes = Bindings::load([library](const char* name) {
        return std::string_view(name) == "USC_OpenAnimationBytes" ? nullptr : symbol(library, name);
    });
    CHECK(no_bytes.check(Profile::files) && !no_bytes.check(Profile::bytes));
    CHECK(std::string_view(no_bytes.check(Profile::bytes).missing) == "USC_OpenAnimationBytes");
    const auto incomplete = Bindings::load([library](const char* name) {
        return std::string_view(name) == "PluginCoreUnInit" ? nullptr : symbol(library, name);
    });
    CHECK(!incomplete.check(Profile::plugin_events) && incomplete.check(Profile::events));
    EXPECT(events.PluginCoreSetEventName(USC_TEXT("@Idle_Red")), USC_NOT_VALID_STATE);
    CHECK(all.PluginGetRGB(18, 52, 86) == 0x563412);
    if (online) {
        USC_AppInfo app{USC_TEXT("Cooperative subset"), {}, {}, USC_SUPPORT_KEYBOARD, USC_GAME};
        OK(events.PluginCoreInitSDK(&app));
        OK(events.PluginCoreSetEventName(USC_TEXT("@Idle_Red")));
        OK(events.PluginCoreUnInit());
    }
}

void labels(Module library) {
    using namespace unsynapsed::chroma;
    const auto api = Bindings::load([library](const char* name) { return symbol(library, name); });
    LabelSession player(api);
    USC_AppInfo app{USC_TEXT("Local labels"), {}, {}, USC_SUPPORT_ALL, USC_GAME};
    EXPECT(player.play(USC_TEXT("private.chroma"), true).status, USC_NOT_VALID_STATE);
    EXPECT(player.start(false, app), USC_SERVICE_NOT_ACTIVE);
    EXPECT(player.start(true, app, {USC_TEXT("private.chroma")}), USC_INVALID_PARAMETER);
    EXPECT(player.start(true, app, {USC_TEXT("private/file")}), USC_INVALID_PARAMETER);
    EXPECT(player.start(true, app, {USC_TEXT("C:\\private")}), USC_INVALID_PARAMETER);
    EXPECT(player.start(true, app, {USC_TEXT("")}), USC_INVALID_PARAMETER);
    const USC_Char invalid[] = {static_cast<USC_Char>(0xd800), 0};
    EXPECT(player.start(true, app, {invalid}), USC_INVALID_PARAMETER);
    EXPECT(player.start(true, app, {USC_TEXT("Turn;fallback=Other")}), USC_INVALID_PARAMETER);
    EXPECT(player.start(true, app, {USC_TEXT("Turn=Other")}), USC_INVALID_PARAMETER);
    EXPECT(player.start(true, app, {USC_TEXT(" Turn")}), USC_INVALID_PARAMETER);
    EXPECT(player.start(true, app, {USC_TEXT("Turn\u3000")}), USC_INVALID_PARAMETER);
    for (const auto c : {0x1f, 0x7f, 0x9f, 0x202a, 0x202e, 0x2066, 0x2069}) {
        const USC_Char bad[] = {'A', static_cast<USC_Char>(c), 'B', 0};
        EXPECT(player.start(true, app, {USC_TEXT("@Idle_Red"), bad}), USC_INVALID_PARAMETER);
    }
    const std::basic_string<USC_Char> too_long(129, 'x');
    EXPECT(player.start(true, app, {too_long}), USC_INVALID_PARAMETER);
    std::basic_string<USC_Char> limit;
    for (int i = 0; i < 128; ++i) {
        limit.push_back(static_cast<USC_Char>(0xd83c));
        limit.push_back(static_cast<USC_Char>(0xdf08));
    }
    OK(player.start(true, app, {USC_TEXT("@Idle_Red"), limit}));
    EXPECT(player.start(true, app), USC_ALREADY_INITIALIZED);
    {
        LabelSession second(api);
        EXPECT(second.start(true, app), USC_ALREADY_INITIALIZED);
    }
    api.PluginUseForwardChromaEvents(true);
    const auto hidden = player.play(USC_TEXT("Unapproved_Level"), false);
    CHECK(!hidden.event_requested && hidden.clip < 0 && hidden.status == USC_NOT_FOUND);
    const auto local = player.play(USC_TEXT("private.chroma"), true);
    CHECK(!local.event_requested && local.clip >= 0 && local.status == USC_SUCCESS);
    CHECK(api.PluginIsPlaying(local.clip));
    const auto cue = player.play(USC_TEXT("@Idle_Red"), false);
    CHECK(cue.event_requested && cue.clip < 0 && cue.status == USC_SUCCESS);
    OK(player.close());
    EXPECT(player.close(), USC_NOT_VALID_STATE);
    OK(player.start(true, app));
    EXPECT(player.play(USC_TEXT("@Idle_Red"), false).status, USC_NOT_FOUND);
    // The scoped cleanup releases this second session.
}

// This also runs against an isolated instance of the Rust server. Keep
// frames live until the harness has examined its snapshot and closed stdin.
void exercise(Api& api, bool wait) {
    USC_AppInfo app{USC_TEXT("UnSynapsed native test"), {}, {}, USC_SUPPORT_ALL, USC_GAME};
    OK(api.InitSDK(&app));
    USC_Bool active = 0;
    USC_DeviceInfo all{USC_DEVICE_ALL, 0};
    OK(api.IsActive(&active));
    OK(api.IsConnected(&all));
    USC_DeviceInfo model{};
    OK(api.QueryDevice(huntsman, &model));
    CHECK(model.type == USC_DEVICE_KEYBOARD && model.connected == 2);
    OK(api.SetEventName(USC_TEXT("@Idle_Red")));
    OK(api.SetEventName(USC_TEXT("Unmapped_Lighting_Event")));
    OK(api.SetEventName(USC_TEXT("Test \"雪\" 🎨")));
    EXPECT(api.SetEventName(USC_TEXT("Test\\Event")), USC_INVALID_PARAMETER);
    OK(api.PluginCoreSetEventName(USC_TEXT("@Heal_Haptic")));
    EXPECT(api.SetEventName(USC_TEXT("@Idle_Red;hotkeys=")), 87);
    uint32_t color = 0x001e140a;
    OK(api.CreateEffect(desktop, 6, &color, nullptr));
    USC_KeyboardKeys keys{};
    keys.key[2][3] = 0x010000ff;
    USC_Guid id{};
    OK(api.CreateKeyboardEffect(8, &keys, &id));
    CHECK(id != USC_Guid{});
    OK(api.SetEffect(id));
    OK(api.DeleteEffect(id));
    EXPECT(api.SetEffect(id), 1168);
    OK(api.CreateMouseEffect(9, &color, nullptr));
    OK(api.CreateHeadsetEffect(1, &color, nullptr));
    OK(api.CreateMousepadEffect(4, &color, nullptr));
    OK(api.CreateKeypadEffect(5, &color, nullptr));
    OK(api.CreateChromaLinkEffect(2, &color, nullptr));
    if (wait) {
        OK(api.PluginCoreQueryDevice(chromabox, &model));
        CHECK(model.type == USC_DEVICE_ACCESSORY && model.connected == 1);
        USC_GenericCustom plane{};
        plane.size = sizeof plane;
        for (uint32_t strip = 0; strip < 4; ++strip)
            for (uint32_t led = 0; led < 16; ++led)
                plane.color[strip][led] = 0x330000 | (led << 8) | strip;
        OK(api.CreateEffect(chromabox, USC_GENERIC_CUSTOM, &plane, nullptr));
    }
    OK(api.SetEventName(USC_TEXT("")));
    OK(api.PluginCoreSetEventName(USC_TEXT("")));
    std::printf("READY active=%d connected=%u\n", active, all.connected);
    std::fflush(stdout);
    if (wait) (void)std::getchar();
    OK(api.UnInit());
}

void contract(Api& api) {
    USC_AppInfo app{USC_TEXT("Tests \"雪\" \\ 🎨"), USC_TEXT("ignored"), {USC_TEXT("ignored"), USC_TEXT("ignored")}, 63, 1};
    EXPECT(api.InitSDK(nullptr), 87);
    app.category = 3;
    EXPECT(api.InitSDK(&app), 87);
    app.category = 1;
    app.supported = 64;
    EXPECT(api.InitSDK(&app), 87);
    app.supported = 63;
    auto invalid = app;
    invalid.title[0] = 0xd800;
    EXPECT(api.InitSDK(&invalid), 87);
    std::fill_n(invalid.title, 256, 'x');
    EXPECT(api.InitSDK(&invalid), 87);
    OK(api.InitSDK(&app));
    EXPECT(api.Init(), 1247);
    EXPECT(api.IsActive(nullptr), 87);
    EXPECT(api.IsConnected(nullptr), 87);
    EXPECT(api.QueryDevice(huntsman, nullptr), 87);
#ifdef _WIN32
    EXPECT(api.RegisterEventNotification(nullptr), 87);
    OK(api.UnregisterEventNotification());
#else
    EXPECT(api.RegisterEventNotification(nullptr), 50);
    EXPECT(api.UnregisterEventNotification(), 50);
#endif
    EXPECT(api.SetEventName(nullptr), 87);
    EXPECT(api.SetEventName(std::basic_string<USC_Char>(129, 'a').c_str()), 87);
    OK(api.SetEventName(USC_TEXT("Test \"雪\" 🎨")));

    USC_Bool active = 1;
    OK(api.IsActive(&active));
    CHECK(!active);
    for (uint32_t type : {1u, 2u, 3u, 4u, 5u, 8u, 255u}) {
        USC_DeviceInfo device{type, 10};
        OK(api.IsConnected(&device));
        CHECK(device.connected == (type == 1 || type == 8 || type == 255 ? 1u : 0u));
    }

    uint32_t color = 0x012345;
    USC_Guid id{};
    OK(api.CreateKeyboardEffect(4, &color, &id));
    CHECK(id == huntsman);
    OK(api.SetEffect(id));
    OK(api.DeleteEffect(id));
    EXPECT(api.DeleteEffect(id), 1168);
    EXPECT(api.CreateKeyboardEffect(4, nullptr, &id), 87);
    EXPECT(api.CreateKeyboardEffect(77, nullptr, &id), 50);
    CHECK(id == huntsman);
    USC_MouseStatic mouse{0, color};
    EXPECT(api.CreateMouseEffect(6, &mouse, nullptr), 50);
    mouse.led = 0xffff;
    OK(api.CreateMouseEffect(6, &mouse, nullptr));
    uint32_t invalid_color = 0x01000000;
    EXPECT(api.CreateHeadsetEffect(1, &invalid_color, nullptr), 87);

    USC_KeyboardExtended keys{};
    keys.color[7][23] = 11;
    keys.key[5][21] = 0xff000011;
    OK(api.CreateKeyboardEffect(9, &keys, nullptr));
    uint32_t matrix[19][37]{};
    matrix[0][0] = 12;
    matrix[18][36] = 13;
    OK(api.CreateEffect(desktop, 7, matrix, nullptr));
    USC_GenericStatic single{sizeof(USC_GenericStatic), 0, color};
    OK(api.CreateEffect(huntsman, 6, &single, nullptr));
    single.param = 1;
    EXPECT(api.CreateEffect(huntsman, 6, &single, nullptr), 50);
    USC_GenericCustom model{};
    EXPECT(api.CreateEffect(huntsman, 7, &model, nullptr), 87);
    model.size = sizeof model;
    model.color[29][29] = 14;
    OK(api.CreateEffect(huntsman, 7, &model, nullptr));

    uint32_t cells[132]{};
    for (uint32_t i = 0; i < 132; ++i) cells[i] = i;
    OK(api.CreateKeyboardEffect(2, cells, nullptr));
    OK(api.CreateMouseEffect(3, cells, nullptr));
    OK(api.CreateMouseEffect(8, cells, nullptr));
    OK(api.CreateHeadsetEffect(4, cells, nullptr));
    OK(api.CreateMousepadEffect(2, cells, nullptr));
    OK(api.CreateMousepadEffect(6, cells, nullptr));
    OK(api.CreateKeypadEffect(2, cells, nullptr));
    OK(api.CreateChromaLinkEffect(1, cells, nullptr));
    OK(api.CreateChromaLinkEffect(0, nullptr, nullptr));
    int custom[900]{};
    custom[899] = 41;
    EXPECT(api.PluginCreateEffect(huntsman, 7, custom, 703, nullptr), 87);
    OK(api.PluginCreateEffect(huntsman, 7, custom, 900, nullptr));
    OK(api.PluginCreateEffect(huntsman, 6, custom + 899, 1, nullptr));
    OK(api.UnInit());
    EXPECT(api.UnInit(), 5023);
}

#include "layers.inc"
#include "selectors.inc"

// Each small synthetic GUID selects a response in the private HTTP fixture.
// The production library obtains all type and count data from the host.
void query_devices(Api& api) {
    const auto model = [](uint32_t n) { return USC_Guid{n, 0, 0, {}}; };
    OK(api.Init());
    USC_DeviceInfo info{77, 66};
    EXPECT(api.QueryDevice(desktop, &info), USC_NOT_SUPPORTED);
    EXPECT(api.PluginCoreQueryDevice(model(16), &info), USC_DEVICE_NOT_AVAILABLE);
    EXPECT(api.QueryDevice(USC_Guid{}, &info), USC_INVALID_PARAMETER);
    CHECK(info.type == 77 && info.connected == 66);
    for (uint32_t type = 1; type <= 8; ++type) {
        OK(api.QueryDevice(model(type), &info));
        CHECK(info.type == type && info.connected == (type == 8 ? UINT32_MAX : type - 1));
    }
    for (uint32_t i = 9; i <= 15; ++i) {
        EXPECT(api.QueryDevice(model(i), &info), USC_INVALID_DATA);
        CHECK(info.type == USC_DEVICE_ACCESSORY && info.connected == UINT32_MAX);
    }
    OK(api.PluginCoreQueryDevice(chromabox, &info));
    CHECK(info.type == USC_DEVICE_ACCESSORY && info.connected == 1);
    OK(api.PluginCoreQueryDevice(huntsman, &info));
    CHECK(info.type == USC_DEVICE_KEYBOARD && info.connected == 2);
    OK(api.IsConnected(&info));
    CHECK(info.type == USC_DEVICE_KEYBOARD && info.connected == 1);
    OK(api.UnInit());

    USC_AppInfo app{USC_TEXT("Model queries"), {}, {}, USC_SUPPORT_KEYBOARD | USC_SUPPORT_LINK, USC_GAME};
    OK(api.InitSDK(&app));
    OK(api.QueryDevice(model(USC_DEVICE_SYSTEM), &info));
    CHECK(info.type == USC_DEVICE_SYSTEM && info.connected == 5);
    EXPECT(api.IsConnected(&info), USC_NOT_SUPPORTED);
    // Even a claimed success for a class outside this session is invalid.
    EXPECT(api.QueryDevice(model(USC_DEVICE_SPEAKER), &info), USC_INVALID_DATA);
    CHECK(info.type == USC_DEVICE_SYSTEM && info.connected == 5);
    OK(api.QueryDevice(model(USC_DEVICE_ACCESSORY), &info));
    CHECK(info.type == USC_DEVICE_LINK && info.connected == UINT32_MAX);
    OK(api.UnInit());
}

void plugin(Api& api) {
    CHECK(api.PluginGetRGB(0x12, 0x34, 0x56) == 0x563412);
    CHECK(api.PluginGetRGB(256, 0, 0) == -1);
    CHECK(api.PluginGetMaxLeds(0) == 5 && api.PluginGetMaxLeds(1) == 5);
    CHECK(api.PluginGetMaxLeds(2) == 15 && api.PluginGetMaxLeds(3) == -1);
    CHECK(api.PluginGetMaxRow(0) == 6 && api.PluginGetMaxColumn(0) == 22);
    CHECK(api.PluginGetMaxRow(1) == 4 && api.PluginGetMaxColumn(1) == 5);
    CHECK(api.PluginGetMaxRow(2) == 9 && api.PluginGetMaxColumn(2) == 7);
    CHECK(api.PluginGetMaxRow(3) == 8 && api.PluginGetMaxColumn(3) == 24);
    CHECK(api.PluginGetMaxRow(-1) == -1 && api.PluginGetMaxColumn(4) == -1);

    USC_AppInfo app{USC_TEXT("Plugin runtime"), {}, {}, USC_SUPPORT_ALL, USC_GAME};
    OK(api.PluginCoreInitSDK(&app));
    CHECK(api.PluginIsInitialized());
    EXPECT(api.PluginInit(), 1247);
    USC_Bool active = 0;
    USC_DeviceInfo info{USC_DEVICE_ALL, 0};
    OK(api.PluginCoreIsActive(&active));
    OK(api.PluginCoreIsConnected(&info));
    EXPECT(api.PluginCoreQueryDevice(desktop, &info), 50);
    OK(api.PluginCoreQueryDevice(huntsman, &info));
    CHECK(info.type == USC_DEVICE_KEYBOARD);
    OK(api.PluginCoreSetEventName(USC_TEXT("@Idle_Green;hotkeys=W,A,S,D")));
    OK(api.PluginCoreSetEventName(USC_TEXT("@Idle_Red;hotkeys=Q;hotkey_cooldown=30")));
    OK(api.PluginCoreSetEventName(USC_TEXT("@ClearHotkeys")));
    OK(api.PluginCoreSetEventName(USC_TEXT("")));
    OK(api.SetEventName(USC_TEXT("")));

    int colors[703]{}, keys[132]{};
    for (int i = 0; i < 703; ++i) colors[i] = i + 1;
    keys[47] = 0x01010203;
    EXPECT(api.PluginSetEffectKeyboardCustom2D(USC_2D_MOUSE, colors, keys), 87);
    EXPECT(api.PluginSetEffectKeyboardCustom2D(USC_2D_KEYBOARD, colors, nullptr), 87);
    EXPECT(api.PluginSetEffectCustom1D(USC_1D_LINK, nullptr), 87);
    for (int device = 0; device <= 2; ++device) OK(api.PluginSetEffectCustom1D(device, colors));
    for (int device = 0; device <= 3; ++device) OK(api.PluginSetEffectCustom2D(device, colors));
    OK(api.PluginSetEffectKeyboardCustom2D(USC_2D_KEYBOARD, colors, keys));
    OK(api.PluginSetEffectKeyboardCustom2D(USC_2D_KEYBOARD_EXTENDED, colors, keys));
    USC_Guid id{};
    EXPECT(api.PluginCreateEffect(desktop, 7, colors, 702, &id), 87);
    OK(api.PluginCreateEffect(desktop, 7, colors, 703, &id));
    EXPECT(api.PluginSetEffect(nullptr), 87);
    EXPECT(api.PluginDeleteEffect(nullptr), 87);
    OK(api.PluginSetEffect(&id));
    OK(api.PluginDeleteEffect(&id));
    EXPECT(api.PluginCoreSetEffect(id), 1168);
    OK(api.PluginCoreCreateEffect(desktop, 6, colors, &id));
    OK(api.PluginCoreSetEffect(id));
    OK(api.PluginCoreDeleteEffect(id));
    OK(api.PluginCoreCreateKeyboardEffect(4, colors, nullptr));
    OK(api.PluginCoreCreateMouseEffect(9, colors, nullptr));
    OK(api.PluginCoreCreateHeadsetEffect(1, colors, nullptr));
    OK(api.PluginCoreCreateMousepadEffect(4, colors, nullptr));
    OK(api.PluginCoreCreateKeypadEffect(5, colors, nullptr));
    OK(api.PluginCoreCreateChromaLinkEffect(2, colors, nullptr));
    api.PluginSetStaticColor(USC_1D, USC_1D_LINK, 5);
    api.PluginStaticColor(USC_2D, USC_2D_MOUSE, 6);
    api.PluginSetStaticColorAll(7);
    api.PluginStaticColorAll(8);
    api.PluginClearAnimationType(USC_1D, USC_1D_MOUSEPAD);
    api.PluginClearAll();
    OK(api.PluginCoreUnInit());
    CHECK(!api.PluginIsInitialized());
}

void wait_until_stopped(Api& api, int id) {
    using namespace std::chrono_literals;
    const auto end = std::chrono::steady_clock::now() + 3s;
    while (api.PluginIsPlaying(id)) {
        CHECK(std::chrono::steady_clock::now() < end);
        std::this_thread::sleep_for(10ms);
    }
    CHECK(api.PluginIsInitialized());
}

void animation(Api& api) {
    using namespace std::chrono_literals;
    USC_AppInfo app{USC_TEXT("Animation playback"), {}, {}, USC_SUPPORT_ALL, USC_GAME};
    OK(api.PluginInitSDK(&app));
    CHECK(api.PluginGetAnimationCount() == 0);
    CHECK(api.PluginCreateAnimationInMemory(2, 3) == -1);
    const int id = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD);
    CHECK(id >= 0 && api.PluginGetAnimationId(0) == id);
    CHECK(api.PluginGetAnimationId(-1) == -1 && api.PluginGetAnimationId(1) == -1);
    CHECK(api.PluginGetDeviceType(id) == USC_2D && api.PluginGetDevice(id) == USC_2D_KEYBOARD);
    CHECK(api.PluginGetFrameCount(id) == 1 && api.PluginGetCurrentFrame(id) == 0);

    int colors[192]{}, keys[132]{};
    colors[131] = 13;
    keys[47] = 0x01000102;
    CHECK(api.PluginUpdateFrame(id, 0, 0.125f, colors, 132, keys, 132) == id);
    colors[131] = 14;
    CHECK(api.PluginAddFrame(id, 0.25f, colors, 132) == id);
    CHECK(api.PluginGetFrameCount(id) == 2);
    CHECK(api.PluginGetFrameDuration(id, 2) == 0);
    CHECK(api.PluginGetFrameDuration(id, 1) == 0.25f);
    CHECK(api.PluginGetTotalDuration(id) == 0.375f);
    CHECK(api.PluginAddFrame(id, 1, nullptr, 132) == -1);
    CHECK(api.PluginAddFrame(id, 1, colors, 131) == -1);
    CHECK(api.PluginAddFrame(id, 3601, colors, 132) == -1);
    CHECK(api.PluginAddFrame(id, std::numeric_limits<float>::quiet_NaN(), colors, 132) == -1);
    CHECK(api.PluginUpdateFrame(id, 0, 0, colors, 132, nullptr, 0) == -1);
    CHECK(api.PluginUpdateFrame(id, -1, 1, colors, 132, nullptr, 0) == -1);
    CHECK(api.PluginUpdateFrame(id, 0, 1, colors, 132, keys, 131) == -1);
    keys[47] = 0x02000000;
    CHECK(api.PluginUpdateFrame(id, 0, 1, colors, 132, keys, 132) == -1);
    colors[131] = 0x01000001;
    CHECK(api.PluginUpdateFrame(id, 0, 1, colors, 132, nullptr, 0) == -1);

    float duration = 0;
    CHECK(api.PluginGetFrame(id, 0, &duration, colors, 132, nullptr, 132) == -1);
    CHECK(api.PluginGetFrame(id, 0, &duration, colors, 131, keys, 132) == -1);
    CHECK(api.PluginGetFrame(id, 0, nullptr, colors, 132, keys, 132) == -1);
    CHECK(duration == 0 && colors[131] == 0x01000001 && keys[47] == 0x02000000);
    CHECK(api.PluginGetFrame(id, 0, &duration, colors, 132, keys, 132) == id);
    CHECK(duration == 0.125f && colors[131] == 13 && keys[47] == 0x01000102);
    CHECK(api.PluginUnloadAnimation(id) == id && api.PluginLoadAnimation(id) == id);
    CHECK(api.PluginPlayAnimation(id) == id);
    wait_until_stopped(api, id);
    CHECK(api.PluginGetCurrentFrame(id) == 1);
    api.PluginPlayAnimationFrame(id, 2, true);
    CHECK(!api.PluginIsPlaying(id));
    api.PluginPlayAnimationFrame(id, 1, true);
    CHECK(api.PluginHasAnimationLoop(id));
    CHECK(api.PluginIsPlayingType(USC_2D, USC_2D_KEYBOARD));
    api.PluginPauseAnimation(id);
    CHECK(!api.PluginIsPlaying(id) && api.PluginIsAnimationPaused(id));
    api.PluginSetCurrentFrame(id, 0);
    api.PluginSetCurrentFrame(id, -1);
    std::this_thread::sleep_for(280ms);
    CHECK(api.PluginGetCurrentFrame(id) == 0);
    api.PluginResumeAnimation(id, false);
    wait_until_stopped(api, id);
    CHECK(!api.PluginHasAnimationLoop(id) && api.PluginGetCurrentFrame(id) == 1);

    const int ext = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    CHECK(ext >= 0 && api.PluginGetAnimationCount() == 2);
    colors[191] = 39;
    CHECK(api.PluginUpdateFrame(ext, 0, 1, colors, 192, keys, 132) == ext);
    api.PluginPlayAnimationLoop(id, true);
    api.PluginSetCurrentFrame(id, 1);
    api.PluginPlayAnimationLoop(ext, true);
    CHECK(!api.PluginIsPlaying(id) && api.PluginIsPlaying(ext));
    api.PluginStopAnimationType(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    CHECK(!api.PluginIsPlaying(ext));
    CHECK(api.PluginCloseAnimation(ext) == ext && api.PluginCloseAnimation(ext) == -1);

    const int link = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK);
    CHECK(link >= 0 && link != ext && api.PluginGetAnimationId(1) == link);
    CHECK(api.PluginUpdateFrame(link, 0, 1, colors, 5, keys, 132) == -1);
    colors[4] = 91;
    CHECK(api.PluginUpdateFrame(link, 0, 0.0001f, colors, 5, nullptr, 0) == link);
    api.PluginPlayAnimationLoop(id, true);
    api.PluginPlayAnimationLoop(link, true);
    std::this_thread::sleep_for(320ms);
    CHECK(api.PluginIsPlaying(id) && api.PluginIsPlaying(link));
    OK(api.CreateKeyboardEffect(0, nullptr, nullptr));
    CHECK(!api.PluginIsPlaying(id) && api.PluginIsPlaying(link));
    CHECK(api.PluginStopAnimation(link) == link);
    CHECK(api.PluginResetAnimation(id) == id);
    CHECK(api.PluginGetFrameCount(id) == 1 && api.PluginGetCurrentFrame(id) == 0);
    CHECK(api.PluginGetFrame(id, 0, &duration, colors, 132, keys, 132) == id);
    CHECK(duration == 0.1f && colors[131] == 0 && keys[47] == 0);
    api.PluginPlayAnimationLoop(id, true);
    api.PluginStopAll();
    CHECK(!api.PluginIsPlaying(id));
    api.PluginPlayAnimationLoop(id, true);
    api.PluginClearAll();
    CHECK(!api.PluginIsPlaying(id));
    api.PluginCloseAll();
    CHECK(api.PluginGetAnimationCount() == 0 && api.PluginGetFrameCount(id) == -1);
    OK(api.PluginUninit());
    EXPECT(api.PluginUninit(), -1);
    EXPECT(api.UnInit(), USC_NOT_VALID_STATE);
}

void editing(Api& api) {
    constexpr int w = 0x0203, a = 0x0302, s = 0x0303, d = 0x0304;
    const int group[]{w, a, s, d};
    const int bad[]{w, 0xffff};
    const int pair[]{s, d};
    CHECK(api.PluginGetPlayingAnimationCount() == -1);
    OK(api.PluginInit());
    const int link = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK);
    const int keyboard = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD);
    const int extended = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    CHECK(link >= 0 && keyboard > link && extended > keyboard);
    CHECK(api.PluginGetPlayingAnimationCount() == 0 && api.PluginGetPlayingAnimationId(0) == -1);

    int colors[132]{}, keys[132]{};
    colors[47] = 0x040506;
    CHECK(api.PluginAddFrame(keyboard, 0.25f, colors, 132) == keyboard);
    CHECK(api.PluginOverrideFrameDuration(keyboard, 5) == keyboard);
    CHECK(api.PluginOverrideFrameDuration(keyboard, 0) == -1);
    CHECK(api.PluginOverrideFrameDuration(keyboard, std::numeric_limits<float>::infinity()) == -1);
    CHECK(api.PluginGetTotalDuration(keyboard) == 10);
    CHECK(api.PluginGetFrameDuration(keyboard, 0) == 5 && api.PluginGetFrameDuration(keyboard, 1) == 5);
    CHECK(api.PluginOverrideFrameDuration(link, 5) == link);
    for (int id : {link, keyboard, extended}) CHECK(api.PluginLoadAnimation(id) == id);

    api.PluginSet1DColor(link, 0, 4, 11);
    api.PluginSet1DColor(link, 0, 4, 0x01000000);
    api.PluginSet1DColor(link, 0, -1, 9);
    api.PluginSet2DColor(link, 0, 0, 4, 9);
    api.PluginSetKeyColor(link, 0, w, 9);
    CHECK(api.PluginGet1DColor(link, 0, 4) == 11);
    CHECK(api.PluginGet1DColor(link, 0, 5) == -1 && api.PluginGet1DColor(link, 1, 0) == -1);
    CHECK(api.PluginGet2DColor(link, 0, 0, 0) == -1 && api.PluginGetKeyColor(link, 0, w) == -1);
    CHECK(api.PluginPreviewFrame(link, 0) == link);

    api.PluginSet2DColor(keyboard, 0, 2, 3, 0x010203);
    api.PluginSet2DColor(keyboard, 0, 2, 3, -1);
    api.PluginSet2DColor(keyboard, 0, 2, 3, 0x01010204);
    CHECK(api.PluginGet2DColor(keyboard, 0, 2, 3) == 0x010203);
    CHECK(api.PluginGetKeyColor(keyboard, 0, w) == 0x010203);
    CHECK(api.PluginGetKeyColor(keyboard, 1, w) == 0x040506);
    CHECK(api.PluginGet1DColor(keyboard, 0, 0) == -1);
    CHECK(api.PluginGet2DColor(keyboard, 0, 0, 22) == -1);
    CHECK(api.PluginGet2DColor(keyboard, 0, 6, 0) == -1);
    for (int key : {-1, 0x0016, 0x0600, 0xffff, 0x10000}) {
        CHECK(api.PluginGetKeyColor(keyboard, 0, key) == -1);
    }

    api.PluginSetKeyColor(keyboard, 1, w, 0);
    CHECK(api.PluginGetKeyColor(keyboard, 1, w) == 0);
    // Some clients pass the override flag themselves, including for black.
    api.PluginSetKeyColor(keyboard, 0, w, 0x01000000);
    api.PluginSetKeysColor(keyboard, 1, group, 4, 0x01005678);
    api.PluginSetKeyColorAllFrames(keyboard, a, 0x334455);
    api.PluginSetKeysColorAllFrames(keyboard, pair, 2, 0x01001122);
    api.PluginSetKeysColorAllFrames(keyboard, bad, 2, 1);
    api.PluginSetKeysColorAllFrames(keyboard, group, 133, 1);
    api.PluginSetKeysColor(keyboard, 1, nullptr, 1, 1);
    api.PluginSetKeysColor(keyboard, 1, bad, 2, 1);
    api.PluginSetKeyColor(keyboard, -1, w, 1);
    api.PluginSetKeyColorAllFrames(keyboard, w, 0x02000000);
    api.PluginSetKeysColorAllFrames(keyboard, pair, 2, -1);
    CHECK(api.PluginGetKeyColor(keyboard, 0, w) == 0);
    CHECK(api.PluginGetKeyColor(keyboard, 1, w) == 0x5678);
    for (int frame = 0; frame < 2; ++frame) {
        CHECK(api.PluginGetKeyColor(keyboard, frame, a) == 0x334455);
        CHECK(api.PluginGetKeyColor(keyboard, frame, s) == 0x1122);
        CHECK(api.PluginGetKeyColor(keyboard, frame, d) == 0x1122);
        CHECK(api.PluginPreviewFrame(keyboard, frame) == keyboard);
        CHECK(api.PluginGetCurrentFrame(keyboard) == frame && !api.PluginIsPlaying(keyboard));
    }
    float seconds = 0;
    CHECK(api.PluginGetFrame(keyboard, 0, &seconds, colors, 132, keys, 132) == keyboard);
    CHECK(seconds == 5 && colors[47] == 0x010203 && keys[47] == 0x01000000);

    api.PluginSet2DColor(extended, 0, 3, 4, 0x13579b);
    api.PluginSet2DColor(extended, 0, 7, 23, 19);
    CHECK(api.PluginGetKeyColor(extended, 0, w) == 0x13579b);
    CHECK(api.PluginGet2DColor(extended, 0, 7, 23) == 19);
    api.PluginSetKeyColor(extended, 0, w, 0xabcdef);
    CHECK(api.PluginGetKeyColor(extended, 0, w) == 0xabcdef);
    CHECK(api.PluginGet2DColor(extended, 0, 3, 4) == 0x13579b);
    CHECK(api.PluginPreviewFrame(extended, 0) == extended);

    api.PluginPlayAnimationLoop(keyboard, true);
    api.PluginPlayAnimationLoop(link, true);
    CHECK(api.PluginGetPlayingAnimationCount() == 2);
    CHECK(api.PluginGetPlayingAnimationId(0) == link && api.PluginGetPlayingAnimationId(1) == keyboard);
    CHECK(api.PluginGetPlayingAnimationId(-1) == -1 && api.PluginGetPlayingAnimationId(2) == -1);
    CHECK(api.PluginPreviewFrame(link, 1) == -1 && api.PluginIsPlaying(link));
    CHECK(api.PluginOverrideFrameDuration(link, 6) == link);
    api.PluginPauseAnimation(keyboard);
    CHECK(api.PluginOverrideFrameDuration(keyboard, 6) == keyboard);
    CHECK(api.PluginGetPlayingAnimationCount() == 1 && api.PluginGetPlayingAnimationId(0) == link);
    CHECK(api.PluginPreviewFrame(extended, 0) == extended);
    CHECK(!api.PluginIsAnimationPaused(keyboard) && api.PluginIsPlaying(link));
    api.PluginStopAll();
    CHECK(api.PluginGetPlayingAnimationCount() == 0);
    OK(api.PluginUninit());
}

void bounds(Api& api) {
    OK(api.PluginCoreInit());
    for (int i = 0; i < 64; ++i) CHECK(api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK) >= 0);
    CHECK(api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK) == -1);
    api.PluginCloseAll();
    const int first = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK);
    const int second = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK);
    const int last = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK);
    int colors[5]{};
    for (int i = 1; i < 1024; ++i) CHECK(api.PluginAddFrame(first, 1, colors, 5) == first);
    CHECK(api.PluginAddFrame(first, 1, colors, 5) == -1);
    for (int i = 1; i < 1023; ++i) CHECK(api.PluginAddFrame(second, 1, colors, 5) == second);
    CHECK(api.PluginAddFrame(last, 1, colors, 5) == -1);
    CHECK(api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK) == -1);
    CHECK(api.PluginCloseAnimation(first) == first);
    CHECK(api.PluginAddFrame(last, 1, colors, 5) == last);
    api.PluginPlayAnimationLoop(last, true);
    CHECK(api.PluginIsPlaying(last));
    OK(api.UnInit()); // Closes an active loop and invalidates all IDs.
    OK(api.PluginInit());
    CHECK(api.PluginGetAnimationCount() == 0);
    CHECK(api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK) != last);
    CHECK(api.PluginPlayAnimation(last) == -1);
    OK(api.UnInit());
}

// Synthetic v1 files. All lengths and words are little-endian and use
// the file layout, independent of the C++ runtime's object representation.
std::vector<uint8_t> clip_bytes(uint8_t type, uint8_t device, uint32_t pixels,
                                uint32_t frames = 2, float seconds = 60.f) {
    std::vector<uint8_t> data{1, 0, 0, 0, type, device};
    const auto word = [&](uint32_t value) {
        for (unsigned bit = 0; bit < 32; bit += 8)
            data.push_back(static_cast<uint8_t>(value >> bit));
    };
    word(frames);
    for (uint32_t n = 0; n < frames; ++n) {
        word(std::bit_cast<uint32_t>(seconds));
        for (uint32_t i = 1; i <= pixels; ++i) word(n * pixels + i);
    }
    return data;
}

void editor_names(Api& api, int id) {
    using Label = std::basic_string<USC_Char>;
    const USC_Char high[]{0xd800, 'x', 0};
    const USC_Char low[]{0xdc00, 0};
    const Label full(1023, 'x'), long_name(1024, 'x');
    const std::vector<USC_Char> unterminated(1024, 'x');
    const int before = api.PluginGetAnimationCount();
    CHECK(api.PluginCopyAnimation(id, nullptr) == -1);
    for (const auto name : {high, low, USC_TEXT(""), USC_TEXT("bad\tlabel"),
                            long_name.c_str(), unterminated.data()}) {
        CHECK(api.PluginCopyAnimation(id, name) == -1);
        api.PluginCopyAnimationName(name, USC_TEXT("copy.chroma"));
        api.PluginFillColorAllFramesName(name, 65);
        CHECK(api.PluginGet1DColorName(name, 0, 0) == -1);
    }
    CHECK(api.PluginGetAnimationCount() == before);
    const int edge = api.PluginCopyAnimation(id, full.c_str());
    CHECK(edge >= 0 && api.PluginGetAnimation(full.c_str()) == edge);
    CHECK(api.PluginCloseAnimation(edge) == edge);
}

void edit_strip(Api& api) {
    constexpr auto name = USC_TEXT("template.chroma");
    constexpr auto target = USC_TEXT("copy.chroma");
    // A file exists at each path, but editing must never open either.
    api.PluginCopyAnimationName(name, target);
    api.PluginMakeBlankFramesName(name, 1, 60, 2);
    api.PluginSet1DColorName(name, 0, 0, 66);
    CHECK(api.PluginGetAnimationCount() == 0);
    const int original = api.PluginOpenAnimation(name);
    CHECK(original >= 0 && api.PluginGet1DColorName(name, 1, 0) == 6);
    editor_names(api, original);
    api.PluginPlayAnimationLoop(original, true);
    CHECK(api.PluginCopyAnimation(original, name) == -1);
    const int copy = api.PluginCopyAnimation(original, target);
    CHECK(copy > original && api.PluginGetAnimation(target) == copy);
    CHECK(api.PluginIsPlaying(original) && !api.PluginIsPlaying(copy) && !api.PluginHasAnimationLoop(copy));
    CHECK(api.PluginGetFrameDuration(copy, 1) == 60.f && api.PluginGetCurrentFrame(copy) == 0);
    api.PluginSet1DColorName(target, 0, 2, 44);
    api.PluginSet1DColorName(target, 0, 2, 0x01000000);
    api.PluginSet1DColorName(target, 0, 5, 55);
    api.PluginSet2DColorName(target, 0, 0, 2, 77);
    api.PluginSetKeyColorName(target, 0, 0, 1);
    CHECK(api.PluginGet1DColorName(target, 0, 2) == 44 && api.PluginGet1DColor(original, 0, 2) == 3);
    CHECK(api.PluginGetKeyColorName(target, 0, 0) == -1 && api.PluginGet2DColorName(target, 0, 0, 2) == -1);
    api.PluginFillColor(copy, 1, 12);
    api.PluginInsertFrameName(target, 1, 0);
    CHECK(api.PluginGetFrameCount(copy) == 3 && api.PluginGet1DColor(copy, 0, 4) == 12);
    api.PluginTrimFrameName(target, 2);
    api.PluginInsertFrame(copy, 0, 2); // Insert at end.
    api.PluginTrimFrame(copy, 0);
    CHECK(api.PluginGetFrameCount(copy) == 2 && api.PluginGet1DColor(copy, 1, 0) == 12);
    api.PluginPlayAnimationLoop(copy, true);
    api.PluginAppendAllFrames(original, copy);
    api.PluginAppendAllFramesName(target, target); // Snapshot once.
    CHECK(api.PluginGetFrameCount(copy) == 8 && api.PluginGet1DColor(copy, 7, 4) == 10);
    const int headset = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_HEADSET);
    CHECK(headset >= 0);
    api.PluginAppendAllFrames(headset, copy); // Same dimensions, wrong device.
    api.PluginAppendAllFramesName(USC_TEXT("unknown"), target);
    api.PluginInsertFrame(copy, -1, 0);
    api.PluginInsertFrameName(target, 0, 9);
    api.PluginTrimFrame(copy, 8);
    api.PluginTrimFrameName(target, -1);
    api.PluginMakeBlankFramesName(target, 10, 0, 1);
    CHECK(api.PluginGetFrameCount(copy) == 8 && api.PluginIsPlaying(copy));
    CHECK(api.PluginGet1DColor(copy, 0, 2) == 44 && api.PluginGet1DColor(copy, 2, 2) == 3);
    api.PluginCopyAnimationName(name, target);
    const int next = api.PluginGetAnimation(target);
    CHECK(next > copy && api.PluginGetFrameCount(copy) == -1 && api.PluginGetPlayingAnimationCount() == 0);
    api.PluginPlayAnimationFrame(next, 1, true);
    api.PluginPauseAnimation(next);
    CHECK(api.PluginIsAnimationPaused(next));
    api.PluginMakeBlankFramesName(target, 3, 0.125f, 19);
    CHECK(!api.PluginIsAnimationPaused(next) && api.PluginGetCurrentFrame(next) == 0);
    CHECK(api.PluginGetTotalDuration(next) == 0.375f && api.PluginGet1DColor(next, 2, 4) == 19);
    api.PluginMakeBlankFrames(next, 1, 60, 22);
    api.PluginTrimFrame(next, 0);
    CHECK(api.PluginGetFrameCount(next) == 1 && api.PluginGet1DColor(next, 0, 4) == 22);
}

void edit_keyboard(Api& api) {
    constexpr auto name = USC_TEXT("Keys 🎨");
    constexpr auto mirror = USC_TEXT("Kept");
    constexpr int w = 0x0203;
    const int extended = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    const int ordinary = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD);
    CHECK(extended >= 0 && ordinary >= 0);
    api.PluginMakeBlankFrames(extended, 2, 2.5f, 8);
    api.PluginSetKeyColorAllFrames(extended, w, 0x01010203);
    const int copy = api.PluginCopyAnimation(extended, name);
    CHECK(copy >= 0 && api.PluginGetKeyColorName(name, 1, w) == 0x010203);
    api.PluginAppendAllFrames(ordinary, copy); // Keyboard layouts have different frame shapes.
    CHECK(api.PluginGetFrameCount(copy) == 2);
    int colors[192]{}, keys[132]{};
    colors[3 * 24 + 4] = 0x0b0c0d;
    keys[2 * 22 + 3] = 0x01000000;
    keys[2 * 22 + 4] = std::bit_cast<int>(0xff00ff00u);
    const auto update = [&](float duration, int count, int key_count) {
        return api.PluginUpdateFrameName(name, 1, duration, colors, count, keys, key_count);
    };
    CHECK(update(3.25f, 192, 132) == copy);
    CHECK(api.PluginGetKeyColorName(name, 1, w) == 0);
    CHECK(api.PluginGetKeyColorName(name, 1, w + 1) == 0x00ff00);
    CHECK(api.PluginGet2DColorName(name, 1, 3, 4) == 0x0b0c0d);
    CHECK(update(1, 132, 132) == -1 && update(1, 192, 192) == -1);
    CHECK(api.PluginUpdateFrameName(name, 1, 1, nullptr, 192, keys, 132) == -1);
    CHECK(api.PluginUpdateFrameName(name, 1, 1, colors, 192, nullptr, 132) == -1);
    colors[0] = 0x01000000;
    CHECK(update(1, 192, 132) == -1);
    colors[0] = 0;
    keys[0] = 0x02000000;
    CHECK(update(1, 192, 132) == -1);
    keys[0] = 0;
    for (const auto bad : {0.f, -0.f, -1.f, 3601.f, std::numeric_limits<float>::infinity(),
                           std::numeric_limits<float>::quiet_NaN(), std::bit_cast<float>(0x7f800001u)}) {
        CHECK(update(bad, 192, 132) == -1);
        api.PluginMakeBlankFrames(copy, 1, bad, 1);
    }
    for (const auto bad : {-1, 0, 1025, std::numeric_limits<int>::max()})
        api.PluginMakeBlankFramesName(name, bad, 5, 0);
    CHECK(api.PluginGetTotalDuration(copy) == 5.75f && api.PluginGetFrameCount(copy) == 2);
    api.PluginFillColorAllFrames(copy, 0xaabbcc);
    CHECK(api.PluginGet2DColorName(name, 0, 7, 23) == 0xaabbcc);
    CHECK(api.PluginGetKeyColorName(name, 0, w) == 0x010203); // A fill preserves overrides.
    api.PluginFillColorAllFramesName(name, 0x0203);
    api.PluginFillColorName(name, 1, 0x010101);
    CHECK(api.PluginLoadAnimation(copy) == copy); // The following edits invalidate the cached JSON.
    api.PluginSet2DColorName(name, 1, 3, 4, 0x0b0c0d);
    api.PluginSetKeyColorAllFramesName(name, w, 0x010000bb);
    CHECK(api.PluginGetKeyColorName(name, 1, w) == 0xbb);
    api.PluginSetKeyColorName(name, 1, w, 0x01000000);
    const int first[]{0x0101, 0x0102}, second[]{0x0300, 0x0301}, invalid[]{w, 0x0600};
    api.PluginSetKeysColorAllFramesName(name, first, 2, 0x010000aa);
    api.PluginSetKeysColorName(name, 1, second, 2, 0x010000cc);
    api.PluginSetKeysColorName(name, 1, nullptr, 2, 9);
    api.PluginSetKeysColorName(name, 1, first, 133, 9);
    api.PluginSetKeysColorAllFramesName(name, invalid, 2, 9);
    api.PluginSetKeyColorName(name, 1, w, 0x02000001);
    api.PluginSetKeysColorName(name, 1, second, 2, -1);
    api.PluginFillColorAllFramesName(name, -1);
    api.PluginMakeBlankFrames(copy, 1, 1, 0x01000000);
    CHECK(api.PluginGetKeyColorName(name, 0, w) == 0xbb && api.PluginGetKeyColorName(name, 1, w) == 0);
    CHECK(api.PluginGetKeyColorName(name, 0, 0x0101) == 0xaa && api.PluginGetKeyColorName(name, 0, 0x0300) == 0x0203);
    CHECK(api.PluginGetKeyColorName(name, 1, 0x0301) == 0xcc && api.PluginGetKeyColorName(name, 1, 0x0600) == -1);
    CHECK(api.PluginGetKeyColor(extended, 1, w) == 0x010203);
    api.PluginPreviewFrameName(name, 1);
    api.PluginCopyAnimationName(name, mirror);
    api.PluginMakeBlankFramesName(name, 1, 1, 7);
    CHECK(api.PluginGetKeyColorName(name, 0, w) == 7);
    api.PluginPreviewFrameName(mirror, 1);
    CHECK(api.PluginGetFrameDurationName(mirror, 1) == 3.25f);
}

#include "export.inc"
#include "numeric.inc"
#include "palette.inc"
#include "timeline.inc"
#include "legacy.inc"
#include "device_state.inc"
#include "dialog.inc"

void editor(Api& api) {
    CHECK(api.PluginCopyAnimation(1, USC_TEXT("No session")) == -1);
    CHECK(api.PluginGet1DColorName(USC_TEXT("No session"), 0, 0) == -1);
    OK(api.Init());
    edit_strip(api);
    edit_keyboard(api);
    OK(api.UnInit());
}

void editor_bounds(Api& api) {
    constexpr auto name = USC_TEXT("scratch");
    OK(api.Init());
    const auto keyboard = [&] {
        return api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    };
    const int source = keyboard();
    CHECK(source >= 0);
    api.PluginMakeBlankFrames(source, 1024, 1, 0xffffff);
    api.PluginSetKeyColorAllFrames(source, 0x0515, 3);
    CHECK(api.PluginGetFrameCount(source) == 1024 && api.PluginLoadAnimation(source) == source);
    const int first = api.PluginCopyAnimation(source, name);
    CHECK(first > source && api.PluginLoadAnimation(first) == first);
    CHECK(api.PluginGetKeyColor(first, 1023, 0x0515) == 3 && keyboard() == -1);
    // The session is full. Replacing the same size still fits the
    // post-operation budget, without ever releasing the source.
    const int next = api.PluginCopyAnimation(source, name);
    CHECK(next > first && api.PluginGetFrameCount(first) == -1 && api.PluginGetFrameCount(next) == 1024);
    api.PluginAppendAllFrames(source, next);
    api.PluginInsertFrame(next, 0, 0);
    CHECK(api.PluginGetFrameCount(next) == 1024);
    CHECK(api.PluginCopyAnimation(source, USC_TEXT("extra")) == -1);
    api.PluginMakeBlankFrames(next, 1, 60, 23);
    const int blocker = keyboard();
    CHECK(blocker >= 0);
    api.PluginMakeBlankFrames(blocker, 1023, 60, 2);
    api.PluginPlayAnimationLoop(next, true);
    CHECK(api.PluginCopyAnimation(source, name) == -1);
    api.PluginMakeBlankFrames(next, 2, 1, 42);
    api.PluginInsertFrame(next, 0, 1);
    api.PluginAppendAllFrames(next, next);
    CHECK(api.PluginGetAnimation(name) == next && api.PluginIsPlaying(next));
    CHECK(api.PluginGetFrameCount(next) == 1 && api.PluginGet2DColor(next, 0, 7, 23) == 23);
    api.PluginCloseAll();
    const int small = keyboard();
    CHECK(small >= 0 && api.PluginCopyAnimation(small, name) >= 0);
    for (int i = 2; i < 64; ++i) CHECK(keyboard() >= 0);
    CHECK(keyboard() == -1 && api.PluginCopyAnimation(small, USC_TEXT("extra")) == -1);
    CHECK(api.PluginCopyAnimation(small, name) >= 0 && api.PluginGetAnimationCount() == 64);
    OK(api.UnInit());
}

void editor_concurrent(Api& api) {
    constexpr auto label = USC_TEXT("working");
    OK(api.Init());
    const int source = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK);
    CHECK(source >= 0);
    api.PluginMakeBlankFrames(source, 3, 60, 5);
    api.PluginPlayAnimationLoop(source, true);
    CHECK(api.PluginCopyAnimation(source, label) > source);
    // This name never disappears. Each named operation must resolve and
    // act on it in one transaction while its underlying ID changes.
    std::thread replacing([&] {
        for (int i = 0; i < 100; ++i) CHECK(api.PluginCopyAnimation(source, label) > source);
    });
    std::thread filling([&] {
        for (int i = 0; i < 100; ++i) api.PluginFillColorAllFramesName(label, 9);
    });
    for (int i = 0; i < 100; ++i) {
        const int value = api.PluginGet1DColorName(label, 2, 4);
        CHECK(value == 5 || value == 9);
    }
    filling.join();
    replacing.join();
    CHECK(api.PluginGetAnimationCount() == 2 && api.PluginIsPlaying(source));
    CHECK(api.PluginGet1DColor(source, 2, 4) == 5);
    OK(api.UnInit());
}

void malformed_clips(Api& api) {
    constexpr auto name = USC_TEXT("Not an event");
    const auto bytes = clip_bytes(0, 0, 5);
    const auto rejected = [&](const std::vector<uint8_t>& data) {
        CHECK(api.USC_OpenAnimationBytes(data.data(), data.size(), name) == -1);
        CHECK(api.PluginGetAnimation(name) == -1);
    };
    CHECK(api.USC_OpenAnimationBytes(nullptr, bytes.size(), name) == -1);
    CHECK(api.USC_OpenAnimationBytes(bytes.data(), SIZE_MAX, name) == -1);
    for (size_t n = 0; n < bytes.size(); ++n)
        CHECK(api.USC_OpenAnimationBytes(bytes.data(), n, name) == -1);
    auto extra = bytes;
    extra.push_back(0);
    rejected(extra);
    for (size_t offset : {0u, 4u, 5u, 9u, 57u}) {
        auto data = bytes;
        data[offset] = 255;
        rejected(data);
    }
    rejected(clip_bytes(2, 0, 5));
    rejected(clip_bytes(1, 0, 5));
    rejected(clip_bytes(0, 0, 5, 0));
    rejected(clip_bytes(0, 0, 5, 1025, 0.f));
    for (float seconds : {-0.25f, std::numeric_limits<float>::quiet_NaN(),
                          std::numeric_limits<float>::infinity(), 1801.f, 3601.f})
        rejected(clip_bytes(0, 0, 5, 2, seconds));
    auto signaling = bytes;
    signaling[10] = 1;
    signaling[11] = 0;
    signaling[12] = 0x80;
    signaling[13] = 0x7f;
    rejected(signaling);
    rejected(clip_bytes(0, 0, 5, 750, 4.8001f));
    const USC_Char invalid[] = {0xd800, 0};
    const std::basic_string<USC_Char> too_long(1024, 'A');
    for (const auto bad : {invalid, USC_TEXT(""), USC_TEXT("one\ntwo"), too_long.c_str()}) {
        CHECK(api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), bad) == -1);
        CHECK(api.PluginOpenAnimation(bad) == -1);
        CHECK(api.PluginGetAnimation(bad) == -1 && api.PluginGetAnimationD(bad) == -1);
    }
    CHECK(api.PluginGetAnimationCount() == 0);
}

void clip_limits(Api& api, const USC_Char* file) {
    // Largest supported device and clip. The two clips fill the session.
    const auto bytes = clip_bytes(1, 3, 192, 1024, 0.5f);
    const int a = api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), nullptr);
    const int b = api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), nullptr);
    CHECK(a >= 0 && b > a && api.PluginGetAnimationCount() == 2);
    CHECK(api.PluginGetFrameCount(a) == 1024 && api.PluginGetAnimationName(a)[0] == 0);
    CHECK(api.PluginGet2DColor(b, 1023, 7, 23) == 1024 * 192);
    CHECK(api.PluginGetAnimation(file) == -1 && api.PluginGetAnimationD(file) == -1);
    CHECK(api.PluginGetAnimationCount() == 2);
    const auto tiny = clip_bytes(0, 1, 5, 1, 0.f);
    CHECK(api.USC_OpenAnimationBytes(tiny.data(), tiny.size(), nullptr) == -1);
    CHECK(api.PluginCloseAnimation(a) == a);
    const int short_clip = api.USC_OpenAnimationBytes(tiny.data(), tiny.size(), nullptr);
    CHECK(short_clip > b && api.PluginGetFrameDuration(short_clip, 0) == 0.f);
    api.PluginCloseAll();
    for (float seconds : {0.010f, 0.125f}) {
        const auto clip = clip_bytes(0, 0, 5, 1024, seconds);
        const int id = api.USC_OpenAnimationBytes(clip.data(), clip.size(), nullptr);
        CHECK(id > short_clip && api.PluginGetFrameDuration(id, 0) == seconds);
        CHECK(api.PluginGetFrameDuration(id, 1023) == seconds);
        CHECK(api.PluginCloseAnimation(id) == id);
    }
    const auto oversized = clip_bytes(0, 0, 5, 1025, 0.010f);
    CHECK(api.USC_OpenAnimationBytes(oversized.data(), oversized.size(), nullptr) == -1);
    // A shorter stored frame still consumes 33 ms of the playback budget.
    auto over_hour = clip_bytes(0, 0, 5, 2, 0.010f);
    const uint32_t first = std::bit_cast<uint32_t>(3599.98f);
    for (unsigned i = 0; i < 4; ++i)
        over_hour[10 + i] = static_cast<uint8_t>(first >> (8 * i));
    CHECK(api.USC_OpenAnimationBytes(over_hour.data(), over_hour.size(), nullptr) == -1);
    api.PluginCloseAll();

    const std::basic_string<USC_Char> max_name(1023, 'X');
    const auto hour = clip_bytes(0, 0, 5, 750, 4.8f);
    const int timed = api.USC_OpenAnimationBytes(hour.data(), hour.size(), max_name.c_str());
    CHECK(timed > short_clip && api.PluginGetFrameCount(timed) == 750);
    CHECK(max_name == api.PluginGetAnimationName(timed));
    CHECK(api.PluginCloseAnimation(timed) == timed);

    // 1.111 and 3598.889 seconds written with split binary32 fractions.
    auto split = clip_bytes(0, 0, 5, 2, std::bit_cast<float>(uint32_t{0x3f8e3540}));
    for (unsigned i = 0; i < 4; ++i)
        split[34 + i] = static_cast<uint8_t>(0x4560ee39u >> (8 * i));
    const int exact = api.USC_OpenAnimationBytes(split.data(), split.size(), nullptr);
    CHECK(exact > timed && api.PluginGetFrameCount(exact) == 2);
    CHECK(api.PluginCloseAnimation(exact) == exact);
    ++split[34];
    CHECK(api.USC_OpenAnimationBytes(split.data(), split.size(), nullptr) == -1);

    struct Format { uint8_t type, device; uint32_t count; };
    for (const auto f : {Format{0, 0, 5}, {0, 1, 5}, {0, 2, 15}, {1, 0, 132},
                         {1, 1, 20}, {1, 2, 63}, {1, 3, 192}}) {
        const auto input = clip_bytes(f.type, f.device, f.count);
        const int id = api.USC_OpenAnimationBytes(input.data(), input.size(), nullptr);
        CHECK(id >= 0 && api.PluginGetDeviceType(id) == f.type && api.PluginGetDevice(id) == f.device);
        std::vector<int> colors(f.count);
        float seconds = 0;
        CHECK(api.PluginGetFrame(id, 1, &seconds, colors.data(), static_cast<int>(f.count), nullptr, 0) == id);
        CHECK(colors.back() == static_cast<int>(2 * f.count));
        CHECK(api.PluginCloseAnimation(id) == id);
    }
}

namespace callback {
Api* library = nullptr;
int messages = 0;

void USC_CALL diagnostic(const USC_Char* text) {
    CHECK(text && *text && library);
    ++messages;
    // No caller callback runs on the worker or while holding its gate.
    CHECK(library->PluginIsInitialized());
    if (messages == 1) {
        CHECK(library->PluginSaveAnimation(-1, USC_TEXT("ignored.chroma")) == -1);
    } else {
        library->PluginSetLogDelegate(nullptr);
    }
}
} // namespace callback

void forwarding(Api& api) {
    constexpr auto label = USC_TEXT("Unmapped_Lighting_Event");
    callback::library = &api;
    api.PluginSetLogDelegate(callback::diagnostic);
    OK(api.PluginInit());
    CHECK(callback::messages == 1);
    CHECK(api.PluginSaveAnimation(-1, USC_TEXT("ignored.chroma")) == -1);
    CHECK(callback::messages == 2);
    CHECK(api.PluginSaveAnimation(-1, USC_TEXT("ignored.chroma")) == -1);
    CHECK(callback::messages == 2);
    api.PluginPlayAnimationName(USC_TEXT("Private"), false);
    api.PluginUseForwardChromaEvents(true);
    api.PluginPlayAnimationName(USC_TEXT("@Red_Solid_Chroma;hotkeys=W,A,S,D"), false);
    api.PluginPlayAnimationName(USC_TEXT("clip/secret"), false);
    api.PluginPlayAnimationName(USC_TEXT("clip\\secret"), false);
    api.PluginPlayAnimationName(USC_TEXT("C:local"), false);
    api.PluginPlayAnimationName(USC_TEXT("file.name"), false);
    api.PluginPlayAnimationName(nullptr, false);
    const auto bytes = clip_bytes(0, 0, 5);
    const int id = api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), label);
    CHECK(id >= 0);
    CHECK(api.PluginPlayAnimationNameD(label, 1) == 0);
    CHECK(api.PluginIsPlaying(id));
    api.PluginUseForwardChromaEvents(false);
    api.PluginPlayAnimationName(USC_TEXT("Private"), false);
    OK(api.UnInit());
    OK(api.Init());
    api.PluginPlayAnimationName(USC_TEXT("Private"), false);
    OK(api.UnInit());
    CHECK(callback::messages == 2);
    callback::library = nullptr;
}

void get_animation(Api& api, const USC_Char* file) {
    // The file exists. Ordinary queries, edits and playback controls
    // must not open it when there is no matching clip in memory.
    CHECK(!api.PluginIsPlayingName(file) && !api.PluginHasAnimationLoopName(file));
    CHECK(api.PluginGetDeviceName(file) == -1 && api.PluginGetDeviceTypeNameD(file) == -1);
    CHECK(api.PluginGetFrameCountName(file) == -1 && api.PluginGetTotalDurationName(file) == 0.f);
    CHECK(api.PluginGetCurrentFrameName(file) == -1 && api.PluginGetFrameDurationName(file, 0) == 0.f);
    api.PluginOverrideFrameDurationName(file, 1.f);
    api.PluginSetCurrentFrameName(file, 1);
    api.PluginFillColorAllFramesName(file, 11);
    api.PluginPauseAnimationName(file);
    api.PluginResumeAnimationName(file, true);
    api.PluginStopAnimationName(file);
    api.PluginUnloadAnimationName(file);
    CHECK(api.PluginGetAnimationCount() == 0);

    // A packed strip with the same label wins over the keyboard file.
    const auto data = clip_bytes(0, 0, 5);
    const int packed = api.USC_OpenAnimationBytes(data.data(), data.size(), file);
    CHECK(packed > 0 && api.PluginGetAnimation(file) == packed && api.PluginGetAnimationD(file) == packed);
    CHECK(api.PluginGet1DColorName(file, 0, 4) == 5 && api.PluginGetAnimationCount() == 1);
    api.PluginCloseAnimationName(file);

    const int first = api.PluginGetAnimation(file);
    CHECK(first > packed && api.PluginGet2DColorName(file, 0, 5, 21) == 17);
    api.PluginSet2DColorName(file, 0, 5, 21, 987);
    CHECK(api.PluginGetAnimationD(file) == first && api.PluginOpenAnimation(file) == first);
    CHECK(api.PluginGet2DColor(first, 0, 5, 21) == 987 && api.PluginGetAnimationCount() == 1);
    CHECK(api.PluginSaveAnimation(first, file) == -1 && api.PluginSaveAnimationName(file, file) == -1);
    api.PluginCloseAnimationName(file);
    api.PluginCloseAnimationName(file); // No hidden open/close or ID consumption.
    CHECK(api.PluginGetAnimationD(file) == first + 1.0);
    CHECK(api.PluginGet2DColorName(file, 0, 5, 21) == 17);
    api.PluginCloseAnimationName(file);

    // Concurrent first use through both ABIs must resolve to one new ID.
    int typed = -1;
    std::thread reader([&] { typed = api.PluginGetAnimation(file); });
    const auto numeric = api.PluginGetAnimationD(file);
    reader.join();
    CHECK(typed > first && numeric == typed && api.PluginGetAnimationCount() == 1);
    CHECK(api.PluginCloseAnimation(typed) == typed && api.PluginGetAnimationCount() == 0);
}

void premade(Api& api) {
    using Label = std::basic_string_view<USC_Char>;
    constexpr auto file = USC_TEXT("clips/雪 🎨.CHROMA");
    constexpr auto name = USC_TEXT("@Packed;hotkeys=NOT_AN_EVENT");
    CHECK(api.PluginOpenAnimation(file) == -1);
    CHECK(api.PluginGetAnimation(file) == -1 && api.PluginGetAnimationD(file) == -1);
    CHECK(api.PluginGetAnimationName(123)[0] == 0);
    OK(api.PluginInit());
    malformed_clips(api);
    clip_limits(api, file);

    for (const auto path : {USC_TEXT("clips/no.bin"), USC_TEXT("clips/large.chroma"), USC_TEXT("clips/missing.chroma"),
                            USC_TEXT("clips/trailing.chroma"), USC_TEXT("clips/alias.chroma"),
                            USC_TEXT("clips/folder.chroma"), USC_TEXT("clips/fifo.chroma"),
                            USC_TEXT("clips/../clips/雪 🎨.CHROMA"), USC_TEXT("alias/雪 🎨.CHROMA")}) {
        CHECK(api.PluginOpenAnimation(path) == -1);
        CHECK(api.PluginGetAnimation(path) == -1 && api.PluginGetAnimationD(path) == -1);
    }
    get_animation(api, file);

    auto data = clip_bytes(0, 0, 5);
    const int id = api.USC_OpenAnimationBytes(data.data(), data.size(), name);
    CHECK(id >= 0 && api.PluginGetAnimation(name) == id);
    CHECK(api.USC_OpenAnimationBytes(data.data(), data.size(), name) == -1);
    std::fill(data.begin(), data.end(), uint8_t{0});
    CHECK(api.PluginGetFrameCountName(name) == 2 && api.PluginGetAnimationId(0) == id);
    CHECK(api.PluginGetDeviceTypeName(name) == USC_1D && api.PluginGetDeviceName(name) == USC_1D_LINK);
    int colors[5]{};
    float duration = 0.f;
    CHECK(api.PluginGetFrameName(name, 1, &duration, colors, 5, nullptr, 0) == id);
    CHECK(colors[0] == 6 && colors[4] == 10 && duration == 60.f);
    api.PluginOverrideFrameDurationName(name, 30.f);
    CHECK(api.PluginGetFrameDurationName(name, 1) == 30.f && api.PluginGetTotalDurationName(name) == 60.f);
    api.PluginPlayAnimationName(name, true);
    CHECK(api.PluginIsPlayingName(name) && api.PluginHasAnimationLoopName(name));
    api.PluginPauseAnimationName(name);
    CHECK(api.PluginIsAnimationPausedName(name));
    api.PluginResumeAnimationName(name, false);
    CHECK(api.PluginIsPlayingName(name) && !api.PluginHasAnimationLoopName(name));
    api.PluginSetCurrentFrameName(name, 1);
    CHECK(api.PluginGetCurrentFrameName(name) == 1);
    api.PluginStopAnimationName(name);
    api.PluginPlayAnimationFrameName(name, 1, true);
    CHECK(api.PluginGetCurrentFrameName(name) == 1 && api.PluginIsPlayingName(name));
    api.PluginUnloadAnimationName(name);
    CHECK(!api.PluginIsPlayingName(name));

    api.PluginLoadAnimationName(file);
    const int disk = api.PluginGetAnimation(file);
    CHECK(disk > id && api.PluginOpenAnimation(file) == disk && api.PluginGetAnimationId(1) == disk);
    CHECK(api.PluginGetAnimationCount() == 2 && api.PluginGet2DColor(disk, 1, 5, 21) == 0x123456);
    const auto* snapshot = api.PluginGetAnimationName(id);
    std::thread reader([&] {
        CHECK(Label(api.PluginGetAnimationName(disk)) == file);
        api.PluginCloseAnimationName(name);
    });
    reader.join();
    CHECK(Label(snapshot) == name && api.PluginGetAnimation(name) == -1);
    CHECK(api.PluginGetAnimationName(id)[0] == 0);
    api.PluginPreviewFrameName(file, 1);
    CHECK(api.PluginGetCurrentFrame(disk) == 1);
    api.PluginCloseAnimationName(file);
    CHECK(api.PluginGetAnimationCount() == 0 && api.PluginPlayAnimation(disk) == -1);
    api.PluginPlayAnimationName(file, true); // Open on first use after a close.
    CHECK(api.PluginGetAnimation(file) > disk && api.PluginIsPlayingName(file));
    OK(api.PluginUninit());

    USC_AppInfo restricted{USC_TEXT("Strip only"), {}, {}, USC_SUPPORT_LINK, USC_GAME};
    OK(api.PluginInitSDK(&restricted));
    CHECK(api.PluginGetAnimation(file) == -1 && api.PluginOpenAnimation(file) == -1);
    CHECK(api.PluginGetAnimationD(file) == -1);
    const auto mouse = clip_bytes(1, 2, 63);
    CHECK(api.USC_OpenAnimationBytes(mouse.data(), mouse.size(), name) == -1);
    CHECK(api.PluginGetAnimationCount() == 0);
    OK(api.PluginUninit());
}

// The companion Python fixture owns all files and verifies every HTTP frame.
constexpr auto set_name = USC_TEXT("sets/雪");
constexpr auto set_link = USC_TEXT("sets/雪_ChromaLink.chroma");
constexpr auto set_keyboard = USC_TEXT("sets/雪_Keyboard.chroma");

void composite(Api& api) {
    const auto cwd = fs::current_path();
    api.PluginPlayComposite(set_name, true); // No implicit initialization.
    CHECK(!api.PluginIsInitialized());
    OK(api.Init());
    api.PluginStopComposite(set_name);
    api.PluginUnloadComposite(set_name);
    api.PluginCloseComposite(set_name);
    CHECK(api.PluginGetAnimationCount() == 0);

    const int mouse = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_MOUSE);
    CHECK(mouse >= 0 && api.PluginOverrideFrameDuration(mouse, 60) == mouse);
    api.PluginPlayAnimationLoop(mouse, true);
    // Reject the entire set before its first publication. The first file
    // in each of these fixtures is valid. Do not leak its ID or quota.
    const std::basic_string<USC_Char> too_long(1018, 'x');
    api.PluginPlayComposite(nullptr, true);
    for (const auto name : {USC_TEXT("sets/wrong"), USC_TEXT("sets/broken"), USC_TEXT("sets/over"),
                            USC_TEXT("sets/folder"), USC_TEXT("sets/absent"), USC_TEXT("sets/../sets/雪"),
                            USC_TEXT("sets/"), too_long.c_str()}) {
        api.PluginLoadComposite(name);
        api.PluginPlayComposite(name, true);
        CHECK(api.PluginGetAnimationCount() == 1 && api.PluginIsPlaying(mouse));
    }

    // Combine a packaged member with a two-file set containing an
    // extended keyboard. Loading twice must keep all IDs and edits.
    const auto bytes = clip_bytes(0, 1, 5, 1);
    const int headset = api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), USC_TEXT("sets/雪_Headset.chroma"));
    CHECK(headset >= 0);
    api.PluginLoadComposite(set_name);
    const int link = api.PluginGetAnimation(set_link);
    CHECK(link >= 0 && api.PluginGetDeviceName(set_keyboard) == USC_2D_KEYBOARD_EXTENDED);
    api.PluginSet1DColor(link, 0, 0, 99);
    api.PluginLoadComposite(set_name);
    CHECK(api.PluginGetAnimationCount() == 4 && api.PluginGetPlayingAnimationCount() == 1);
    api.PluginPlayComposite(set_name, true);
    CHECK(api.PluginGetPlayingAnimationCount() == 4 && api.PluginHasAnimationLoop(link));
    CHECK(api.PluginIsPlaying(headset) && api.PluginHasAnimationLoopName(set_keyboard));

    const int other = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD);
    CHECK(other >= 0 && api.PluginOverrideFrameDuration(other, 60) == other);
    api.PluginPlayAnimationLoop(other, true);
    CHECK(!api.PluginIsPlayingName(set_keyboard));
    api.PluginStopComposite(set_name);
    CHECK(api.PluginGetPlayingAnimationCount() == 2 && api.PluginIsPlaying(other) && api.PluginIsPlaying(mouse));
    api.PluginUnloadComposite(set_name);
    CHECK(api.PluginGetAnimation(set_link) == link && api.PluginGet1DColor(link, 0, 0) == 99);
    api.PluginPlayComposite(set_name, false);
    CHECK(!api.PluginIsPlaying(other) && api.PluginIsPlaying(link) && !api.PluginHasAnimationLoop(link));
    api.PluginCloseComposite(set_name);
    CHECK(api.PluginGetFrameCountName(set_link) == -1 && api.PluginGetAnimationCount() == 2);
    CHECK(api.PluginIsPlaying(mouse) && api.PluginPlayAnimation(headset) == -1);
    api.PluginPlayComposite(set_name, false);
    CHECK(api.PluginGetAnimationCount() == 4 && api.PluginGetAnimation(set_link) > link);
    api.PluginCloseAll();

    api.PluginPlayComposite(USC_TEXT("sets/full"), true);
    CHECK(api.PluginGetPlayingAnimationCount() == 6);
    api.PluginUnloadComposite(USC_TEXT("sets/full"));
    CHECK(api.PluginGetPlayingAnimationCount() == 0 && api.PluginGetAnimationCount() == 6);
    api.PluginCloseComposite(USC_TEXT("sets/full"));
    CHECK(api.PluginGetAnimationCount() == 0);
    // No corresponding directory on disk. All content is supplied by the caller.
    CHECK(api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), USC_TEXT("packed/menu_Headset.chroma")) >= 0);
    api.PluginPlayComposite(USC_TEXT("packed/menu"), true);
    CHECK(api.PluginGetPlayingAnimationCount() == 1);
    OK(api.UnInit());

    USC_AppInfo restricted{USC_TEXT("Link only"), {}, {}, USC_SUPPORT_LINK, USC_GAME};
    OK(api.PluginInitSDK(&restricted));
    api.PluginPlayComposite(USC_TEXT("sets/broken"), true); // Invalid keyboard is out of scope.
    CHECK(api.PluginGetAnimationCount() == 1 && api.PluginGetPlayingAnimationCount() == 1);
    OK(api.UnInit());
    CHECK(fs::current_path() == cwd);
}

// Against the actual Rust host with a known synthetic inventory. A valid
// HTTP response can still mean bad parameters, unavailable or unsupported.
void revision_host(Api& api) {
    USC_AppInfo info{USC_TEXT("Routes"), {}, {}, USC_SUPPORT_HEADSET | USC_SUPPORT_MOUSE, USC_GAME};
    OK(api.InitSDK(&info));
    USC_DeviceInfo selector{4, 55};
    OK(api.IsConnected(&selector));
    CHECK(selector.type == USC_DEVICE_MOUSEPAD && !selector.connected);
    selector.type = USC_DEVICE_HEADSET;
    OK(api.IsConnected(&selector));
    CHECK(selector.connected == 1);
    EXPECT(api.QueryDevice(huntsman, &selector), 87);
    CHECK(selector.type == USC_DEVICE_HEADSET && selector.connected == 1);
    selector.type = 9;
    EXPECT(api.IsConnected(&selector), 50);
    CHECK(selector.type == 9 && selector.connected == 1);

    USC_Guid id = desktop;
    const uint32_t base = 0x563412;
    EXPECT(api.CreateKeyboardEffect(USC_KEYBOARD_STATIC, &base, &id), 87);
    EXPECT(api.CreateMouseEffect(USC_MOUSE_REACTIVE, nullptr, &id), 87);
    CHECK(id == desktop);
    // Offering color and duration does not grant physical playback.
    const USC_MouseReactive pulse{USC_MOUSE_ALL_LEDS, USC_DURATION_SHORT, 255};
    EXPECT(api.CreateMouseEffect(USC_MOUSE_REACTIVE, &pulse, nullptr), 50);
    OK(api.CreateMouseEffect(USC_MOUSE_REACTIVE, &pulse, &id));
    EXPECT(api.SetEffect(id), 50);
    OK(api.DeleteEffect(id));
    EXPECT(api.SetEffect(id), 1168);
    USC_MouseStatic wheel{USC_MOUSE_WHEEL, 0x778899};
    EXPECT(api.CreateMouseEffect(USC_MOUSE_STATIC, &wheel, nullptr), 50);
    OK(api.CreateMouseEffect(USC_MOUSE_STATIC, &wheel, &id));
    EXPECT(api.SetEffect(id), 50);
    OK(api.PluginCoreCreateMouseEffect(USC_MOUSE_STATIC2, &base, nullptr));
    OK(api.PluginCoreSetEffect(id));
    OK(api.PluginDeleteEffect(&id));
    EXPECT(api.PluginSetEffect(&id), 1168);
    OK(api.UnInit());
}

void mixed_playback(Api& api, bool legacy, bool mock) {
    USC_AppInfo info{USC_TEXT("Mix"), {}, {}, USC_SUPPORT_KEYBOARD | USC_SUPPORT_LINK, USC_GAME};
    OK(api.InitSDK(&info));
    const auto clip = [&](int type, int device) {
        const int id = api.PluginCreateAnimationInMemory(type, device);
        CHECK(id >= 0 && api.PluginOverrideFrameDuration(id, 60) == id);
        return id;
    };
    const int keys = clip(USC_2D, USC_2D_KEYBOARD);
    const int wide = clip(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    const int link = clip(USC_1D, USC_1D_LINK);
    api.PluginPlayAnimationLoop(link, true);
    api.PluginPlayAnimationLoop(keys, true);
    CHECK(api.PluginIsPlayingType(USC_2D, USC_2D_KEYBOARD_EXTENDED));
    api.PluginStopAnimationType(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    CHECK(!api.PluginIsPlaying(keys) && api.PluginIsPlaying(link));
    api.PluginPlayAnimationLoop(wide, true);
    CHECK(api.PluginIsPlayingType(USC_2D, USC_2D_KEYBOARD));
    CHECK(api.PluginIsPlayingTypeD(USC_2D, USC_2D_KEYBOARD) == 1.);
    api.PluginStopAnimationType(USC_2D, USC_2D_KEYBOARD);
    CHECK(!api.PluginIsPlaying(wide) && api.PluginIsPlaying(link));
    api.PluginPlayAnimationLoop(keys, true);
    const uint32_t color = 19;
    USC_Guid id{};
    OK(api.CreateKeyboardEffect(USC_KEYBOARD_STATIC, &color, &id));
    CHECK(api.PluginIsPlaying(keys));
    EXPECT(api.SetEffect(desktop), 1168);
    CHECK(api.PluginGetPlayingAnimationCount() == 2);
    OK(api.SetEffect(id));
    CHECK(api.PluginIsPlaying(keys) == legacy && api.PluginIsPlaying(link));
    api.PluginPlayAnimationLoop(wide, true);
    OK(api.DeleteEffect(id));
    EXPECT(api.SetEffect(id), 1168);
    CHECK(api.PluginIsPlaying(wide) && api.PluginIsPlaying(link));

    USC_GenericStatic model{sizeof(USC_GenericStatic), 0, color};
    api.PluginSetIdleAnimation(keys);
    api.PluginUseIdleAnimation(USC_IDLE_KEYBOARD, true);
    OK(api.CreateEffect(huntsman, USC_GENERIC_STATIC, &model, nullptr));
    CHECK(api.PluginIsPlaying(wide) == legacy);
    if (!legacy) {
        // Only explicit re-enabling can reveal the idle frame again.
        api.PluginUseIdleAnimation(USC_IDLE_KEYBOARD_EXTENDED, true);
        api.PluginPlayAnimationLoop(wide, true);
        api.PluginPauseAnimation(wide);
        OK(api.PluginCoreCreateEffect(huntsman, USC_GENERIC_STATIC, &model, &id));
        CHECK(api.PluginIsAnimationPaused(wide));
        OK(api.PluginSetEffect(&id));
        CHECK(!api.PluginIsAnimationPaused(wide));
        api.PluginResumeAnimation(wide, true);
        CHECK(!api.PluginIsPlaying(wide) && !api.PluginIsPlaying(keys));
        api.PluginPlayAnimationLoop(keys, true);
        if (mock) {
            for (int invalid : {1, 2, 3, 4}) {
                EXPECT(api.PluginCreateEffect(huntsman, USC_GENERIC_STATIC, &invalid, 1, nullptr),
                       invalid == 1 ? 4319 : 13);
                CHECK(api.PluginGetPlayingAnimationCount() == 2);
            }
        }
    }
    CHECK(api.PluginIsPlaying(link));
    OK(api.CreateKeyboardEffect(USC_KEYBOARD_STATIC, &color, nullptr));
    CHECK(api.PluginGetPlayingAnimationCount() == 1 && api.PluginIsPlaying(link));
    api.PluginPlayAnimationLoop(wide, true);
    OK(api.CreateEffect(desktop, USC_GENERIC_STATIC, &color, &id));
    CHECK(api.PluginGetPlayingAnimationCount() == 2);
    OK(api.PluginCoreSetEffect(id));
    CHECK(api.PluginGetPlayingAnimationCount() == (legacy ? 2 : 0));
    OK(api.CreateEffect(desktop, USC_GENERIC_STATIC, &color, nullptr));
    CHECK(api.PluginGetPlayingAnimationCount() == 0);
    OK(api.UnInit());
}

void idle(Api& api) {
    api.PluginSetIdleAnimationName(set_link);
    api.PluginUseIdleAnimations(true);
    CHECK(!api.PluginIsInitialized());
    OK(api.Init());
    api.PluginSetIdleAnimationName(set_link);
    const int link = api.PluginGetAnimation(set_link);
    CHECK(link >= 0);
    api.PluginUseIdleAnimation(-1, true);
    api.PluginUseIdleAnimation(7, true);
    api.PluginSetIdleAnimation(-1);
    api.PluginUseIdleAnimation(USC_IDLE_LINK, true);
    api.PluginStopAnimationType(USC_1D, USC_1D_LINK);
    api.PluginUseIdleAnimation(USC_IDLE_LINK, true); // No restart or duplicate publication.
    CHECK(!api.PluginIsPlaying(link) && !api.PluginIsPlayingType(USC_1D, USC_1D_LINK));
    CHECK(api.PluginGetPlayingAnimationCount() == 0 && api.PluginGetPlayingAnimationId(0) == -1);

    const int shot = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK);
    CHECK(shot >= 0 && api.PluginOverrideFrameDuration(shot, 60) == shot);
    api.PluginSet1DColor(shot, 0, 0, 77);
    api.PluginPlayAnimationLoop(shot, true);
    api.PluginPauseAnimation(shot);
    CHECK(api.PluginIsAnimationPaused(shot));
    CHECK(api.PluginStopAnimation(shot) == shot); // Reveals the idle.
    CHECK(api.PluginOverrideFrameDuration(shot, 0.05f) == shot);
    CHECK(api.PluginPlayAnimation(shot) == shot);
    wait_until_stopped(api, shot); // Natural completion also reveals it.
    CHECK(api.PluginOverrideFrameDuration(shot, 60) == shot);
    api.PluginSetIdleAnimation(shot);
    api.PluginUseIdleAnimation(USC_IDLE_LINK, false);
    api.PluginSetIdleAnimation(link);

    api.PluginSetIdleAnimationName(set_keyboard);
    api.PluginUseIdleAnimations(true);
    api.PluginPlayComposite(set_name, false);
    CHECK(api.PluginGetPlayingAnimationCount() == 2);
    api.PluginStopComposite(set_name);
    CHECK(api.PluginGetPlayingAnimationCount() == 0);
    api.PluginUseIdleAnimation(USC_IDLE_KEYBOARD_EXTENDED, false);
    api.PluginClearAnimationType(USC_1D, USC_1D_LINK);
    api.PluginStopAnimationType(USC_1D, USC_1D_LINK);
    api.PluginUseIdleAnimation(USC_IDLE_KEYBOARD, true);
    api.PluginUnloadAnimationName(set_keyboard);
    api.PluginUseIdleAnimations(true);
    api.PluginStopAll();
    api.PluginCloseComposite(set_name);
    api.PluginUseIdleAnimations(true);
    CHECK(api.PluginGetAnimationCount() == 1);
    api.PluginCloseAll();
    api.PluginSetIdleAnimationName(set_link);
    OK(api.UnInit());
}

void idle_cycle(Api& api) {
    using namespace std::chrono_literals;
    OK(api.Init());
    auto bytes = clip_bytes(0, 0, 5, 2, 0.05f);
    const int link = api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), nullptr);
    CHECK(link >= 0);
    api.PluginUseIdleAnimations(true);
    api.PluginSetIdleAnimation(link);
    // Wait for the test server to confirm at least one full loop. No
    // dependency on the speed of this machine or an arbitrary sleep.
    const auto end = std::chrono::steady_clock::now() + 3s;
    USC_Bool observed = 0;
    while (!observed) {
        OK(api.IsActive(&observed));
        CHECK(std::chrono::steady_clock::now() < end);
        if (!observed) std::this_thread::sleep_for(10ms);
    }
    api.PluginUseIdleAnimation(USC_IDLE_LINK, false);
    CHECK(!api.PluginIsPlaying(link) && api.PluginGetCurrentFrame(link) == 0);
    OK(api.UnInit());
}

void playback_error(Api& api) {
    OK(api.Init());
    api.PluginPlayComposite(USC_TEXT("sets/full"), true); // Host rejects the second class.
    CHECK(api.PluginGetPlayingAnimationCount() == 0 && api.PluginGetAnimationCount() == 6);
    api.PluginSetIdleAnimationName(USC_TEXT("sets/full_Headset.chroma"));
    api.PluginUseIdleAnimations(true);
    CHECK(api.PluginIsInitialized()); // No automatic retries after rejection.
    api.PluginUseIdleAnimation(USC_IDLE_HEADSET, true); // An explicit retry.
    CHECK(api.PluginIsInitialized());
    api.PluginCloseAll();
    OK(api.UnInit());
}

#ifdef _WIN32
// Exercise only message-only windows owned by this test or its Python
// fixture. No visible windows, hooks or messages to unrelated applications.
HWND test_window() {
    const auto window = CreateWindowExW(0, L"STATIC", L"", 0, 0, 0, 0, 0,
                                        HWND_MESSAGE, nullptr, GetModuleHandleW(nullptr), nullptr);
    CHECK(window);
    return window;
}

void event(HWND window, WPARAM kind, LPARAM value) {
    MSG message{};
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(8);
    while (!PeekMessageW(&message, window, USC_WM_CHROMA_EVENT, USC_WM_CHROMA_EVENT, PM_REMOVE)) {
        CHECK(std::chrono::steady_clock::now() < deadline);
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    CHECK(message.hwnd == window && message.message == WM_APP + 0x2000);
    CHECK(message.wParam == kind && message.lParam == value);
}

void initial_events(HWND window) {
    event(window, 1, 1);
    event(window, 2, 1);
    event(window, 3, 1);
}

void notifications(Api& api, HWND foreign) {
    constexpr auto key = L"UnSynapsedChroma.EventWindow.84EC1EA2";
    HWND window = test_window();
    EXPECT(api.RegisterEventNotification(window), 5023);
    EXPECT(api.UnregisterEventNotification(), 5023);
    OK(api.Init());
    EXPECT(api.RegisterEventNotification(nullptr), 87);
    EXPECT(api.RegisterEventNotification(HWND_BROADCAST), 87);
    EXPECT(api.RegisterEventNotification(HWND_MESSAGE), 87);
    EXPECT(api.RegisterEventNotification(foreign), 87);
    EXPECT(api.RegisterEventNotification(window), 50); // Old status schema.
    EXPECT(api.RegisterEventNotification(window), 13); // Inconsistent grant.
    CHECK(!GetPropW(window, key));
    OK(api.RegisterEventNotification(window));
    EXPECT(api.RegisterEventNotification(window), 1247);
    initial_events(window);
    OK(api.UnInit());
    CHECK(!GetPropW(window, key));

    OK(api.Init());
    OK(api.RegisterEventNotification(window));
    initial_events(window);
    // The first heartbeat repeats the same status. The second revokes
    // access and disables the application. No duplicate events are due.
    event(window, 2, 0);
    event(window, 3, 0);
    OK(api.UnregisterEventNotification());
    OK(api.UnregisterEventNotification());
    CHECK(!GetPropW(window, key));
    CHECK(DestroyWindow(window));
    EXPECT(api.RegisterEventNotification(window), 87);

    window = test_window();
    OK(api.RegisterEventNotification(window));
    initial_events(window);
    // Simulate a reused window whose property no longer belongs to us.
    CHECK(SetPropW(window, key, window));
    OK(api.UnregisterEventNotification());
    CHECK(RemovePropW(window, key) == window);
    OK(api.RegisterEventNotification(window));
    initial_events(window);
    event(window, 1, 0); // Terminal heartbeat failure.
    event(window, 2, 0);
    CHECK(!api.PluginIsInitialized());
    EXPECT(api.UnInit(), 1062);
    CHECK(!GetPropW(window, key));
    MSG message{};
    CHECK(!PeekMessageW(&message, window, USC_WM_CHROMA_EVENT, USC_WM_CHROMA_EVENT, PM_REMOVE));
    CHECK(DestroyWindow(window));
}
#endif

void animation_error(Api& api) {
    OK(api.Init());
    const int id = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_LINK);
    CHECK(id >= 0);
    api.PluginPlayAnimationLoop(id, true);
    wait_until_stopped(api, id);
    CHECK(api.PluginPlayAnimation(id) == -1);
    CHECK(!api.PluginIsPlaying(id));
    OK(api.UnInit());
}

void concurrent(Api& api) {
    std::atomic<int> initialized = 0, stopped = 0;
    auto race = [](auto f) {
        std::vector<std::thread> threads;
        for (uint32_t i = 0; i < 6; ++i) threads.emplace_back(f, i);
        for (auto& thread : threads) thread.join();
    };
    race([&](uint32_t) {
        const auto result = api.Init();
        if (result == 0) ++initialized;
        else CHECK(result == 1247);
    });
    CHECK(initialized == 1);
    race([&](uint32_t lane) {
        for (uint32_t i = 0; i < 180; ++i) {
            uint32_t color = lane * 1000 + i;
            OK(api.CreateKeypadEffect(5, &color, nullptr));
        }
    });
    race([&](uint32_t) {
        const auto result = api.UnInit();
        if (result == 0) ++stopped;
        else CHECK(result == 5023);
    });
    CHECK(stopped == 1);
}

void limits(Api& api) {
    USC_AppInfo app{};
    std::fill_n(app.title, 63, 'x');
    app.title[63] = 0xd83c;
    app.title[64] = 0xdfa8; // One supplementary scalar at the title limit.
    app.title[65] = 'y';
    app.supported = USC_SUPPORT_KEYBOARD | USC_SUPPORT_LINK;
    app.category = USC_APPLICATION;
    OK(api.InitSDK(&app));
    EXPECT(api.CreateMouseEffect(0, nullptr, nullptr), 87);
    CHECK(api.PluginCreateAnimationInMemory(USC_2D, USC_2D_MOUSE) == -1);
    int mouse[63]{};
    EXPECT(api.PluginSetEffectCustom2D(USC_2D_MOUSE, mouse), 87);
    api.PluginStaticColor(USC_2D, USC_2D_MOUSE, 44);
    OK(api.SetEventName(std::basic_string<USC_Char>(128, 'a').c_str()));
    OK(api.UnInit());
}

} // namespace

#ifdef _WIN32
int wmain(int argc, wchar_t** argv) {
#else
int main(int argc, char** argv) {
#endif
    CHECK(argc >= 3);
    if (fs::path(argv[1]) == "--exports") {
        Api production{fs::absolute(argv[2])};
        subset(production.library, false);
        return 0;
    }
    const int value = std::stoi(argv[1]);
    CHECK(value > 1023 && value <= 65535 && value != 54235);
    const auto port = static_cast<uint16_t>(value);
    const auto path = fs::absolute(argv[0]).parent_path() / test_library;
    const fs::path mode(argv[2]);
    if (mode == "--reload") {
        for (int i = 0; i < 8; ++i) {
            Api api(path, port);
            OK(api.Init());
            // Even an early release must not unmap a running heartbeat.
            CHECK(unload(api.library));
            CHECK(loaded(path));
            CHECK(load(path) == api.library);
            OK(api.UnInit());
        }
        return 0;
    }

    Api api(path, port);
    if (mode == "--demo" || mode == "--exercise") {
        exercise(api, mode == "--exercise");
    } else if (mode == "--labels") {
        labels(api.library);
    } else if (mode == "--subset") {
        subset(api.library, true);
    } else if (mode == "--contract") {
        contract(api);
    } else if (mode == "--limits") {
        limits(api);
    } else if (mode == "--plugin") {
        plugin(api);
    } else if (mode == "--layers") {
        layers(api);
    } else if (mode == "--query") {
        query_devices(api);
    } else if (mode == "--selectors") {
        selectors(api);
    } else if (mode == "--bad-selectors") {
        bad_selectors(api);
    } else if (mode == "--animation") {
        animation(api);
    } else if (mode == "--premade") {
        premade(api);
    } else if (mode == "--composite") {
        composite(api);
    } else if (mode == "--revision-host") {
        revision_host(api);
    } else if (mode == "--mixed" || mode == "--mixed-old" || mode == "--mixed-host") {
        mixed_playback(api, mode == "--mixed-old", mode == "--mixed");
    } else if (mode == "--idle") {
        idle(api);
    } else if (mode == "--idle-cycle") {
        idle_cycle(api);
    } else if (mode == "--playback-error") {
        playback_error(api);
#ifdef _WIN32
    } else if (mode == "--notifications") {
        CHECK(argc == 4);
        notifications(api, reinterpret_cast<HWND>(static_cast<uintptr_t>(std::stoull(argv[3]))));
#endif
    } else if (mode == "--bounds") {
        bounds(api);
    } else if (mode == "--export-files") {
        export_files(api);
    } else if (mode == "--forwarding") {
        forwarding(api);
    } else if (mode == "--numeric") {
        numeric(api);
    } else if (mode == "--palette") {
        palette(api);
    } else if (mode == "--editing") {
        editing(api);
    } else if (mode == "--legacy-effects") {
        legacy_effects(api);
    } else if (mode == "--reactive" || mode == "--reactive-old") {
        reactive_effects(api, mode == "--reactive-old");
    } else if (mode == "--timeline") {
        timeline(api);
    } else if (mode == "--device-state") {
        device_state(api);
    } else if (mode == "--editor") {
        editor(api);
    } else if (mode == "--editor-dialog") {
        editor_dialog(api);
    } else if (mode == "--editor-files") {
        editor_files(api);
    } else if (mode == "--editor-denied") {
        editor_denied(api);
    } else if (mode == "--editor-bounds") {
        editor_bounds(api);
    } else if (mode == "--editor-concurrent") {
        editor_concurrent(api);
    } else if (mode == "--animation-error") {
        animation_error(api);
    } else if (mode == "--concurrent") {
        concurrent(api);
    } else if (mode == "--lifetime") {
        OK(api.Init());
        std::this_thread::sleep_for(std::chrono::seconds(16)); // Exceeds the server's 15-second inactivity expiry.
        USC_Bool active = 0;
        OK(api.IsActive(&active));
        OK(api.UnInit());
    } else if (mode == "--bad-id") {
        OK(api.Init());
        USC_Guid output = desktop;
        EXPECT(api.CreateMouseEffect(0, nullptr, &output), 13);
        CHECK(output == desktop);
        OK(api.UnInit());
    } else if (mode == "--bad-status") {
        OK(api.Init());
        USC_DeviceInfo all{USC_DEVICE_ALL, 77};
        EXPECT(api.IsConnected(&all), 13);
        CHECK(all.connected == 77);
        OK(api.UnInit());
    } else if (mode == "--heartbeat-failure") {
        OK(api.Init());
        std::this_thread::sleep_for(std::chrono::seconds(4));
        EXPECT(api.CreateMouseEffect(0, nullptr, nullptr), 1062);
        EXPECT(api.PluginCoreSetEventName(USC_TEXT("")), USC_SERVICE_NOT_ACTIVE);
        EXPECT(api.PluginUninit(), -1);
        EXPECT(api.UnInit(), USC_NOT_VALID_STATE);
    } else if (mode == "--lost") {
        OK(api.Init());
        EXPECT(api.CreateMouseEffect(0, nullptr, nullptr), 13);
        CHECK(!api.PluginIsInitialized());
        EXPECT(api.PluginGetLibraryLoadedState(), USC_SERVICE_NOT_ACTIVE);
        CHECK(api.PluginGetLibraryLoadedStateD() == static_cast<double>(USC_SERVICE_NOT_ACTIVE));
        EXPECT(api.CreateMouseEffect(0, nullptr, nullptr), 1062);
        EXPECT(api.UnInit(), 1062);
        EXPECT(api.UnInit(), 5023);
    } else {
        CHECK(mode == "--init-error" && argc == 4);
        EXPECT(api.Init(), std::stoi(argv[3]));
        EXPECT(api.UnInit(), 5023);
    }
    return 0;
}
