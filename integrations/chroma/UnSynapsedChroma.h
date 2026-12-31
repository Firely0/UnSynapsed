// Independent C ABI for the optional UnSynapsed lighting client.
// Input buffers are borrowed for one call. Use the native Windows packing,
// UTF-16 strings, and 0x00BBGGRR colors. See README.md for supported effects.
#pragma once

#include <stddef.h>
#include <stdint.h>
#ifndef __cplusplus
#include <stdbool.h>
#endif

#ifdef _WIN32
#include <windows.h>
typedef LONG USC_Result;
typedef GUID USC_Guid;
typedef WCHAR USC_Char;
typedef BOOL USC_Bool;
typedef HWND USC_Window;
#define USC_CALL __cdecl
#define USC_API
#define USC_TEXT(s) L##s
#else
typedef int32_t USC_Result;
typedef int32_t USC_Bool;
typedef void* USC_Window;
#ifdef __cplusplus
typedef char16_t USC_Char;
#else
typedef uint16_t USC_Char;
#endif
typedef struct USC_Guid {
    uint32_t Data1;
    uint16_t Data2;
    uint16_t Data3;
    uint8_t Data4[8];
} USC_Guid;
#define USC_CALL
#define USC_API __attribute__((visibility("default")))
#define USC_TEXT(s) u##s
#endif

#ifdef __cplusplus
extern "C" {
#endif

enum {
    USC_SUCCESS = 0, USC_NOT_ENOUGH_MEMORY = 8, USC_INVALID_DATA = 13,
    USC_FAILURE = 31, USC_NOT_SUPPORTED = 50, USC_INVALID_PARAMETER = 87,
    USC_SERVICE_NOT_ACTIVE = 1062, USC_NOT_FOUND = 1168,
    USC_REQUEST_ABORTED = 1235, USC_ALREADY_INITIALIZED = 1247,
    USC_DEVICE_NOT_AVAILABLE = 4319, USC_NOT_VALID_STATE = 5023
};

#pragma pack(push, 8)

typedef struct USC_AppInfo {
    USC_Char title[256];
    USC_Char description[1024]; // Reserved. Never sent.
    struct {
        USC_Char name[256];
        USC_Char contact[256];
    } author;                   // Reserved. Never sent.
    uint32_t supported;         // OR of USC_SUPPORT_* flags.
    uint32_t category;          // USC_APPLICATION or USC_GAME.
} USC_AppInfo;

enum {
    USC_APPLICATION = 1, USC_GAME = 2,
    USC_SUPPORT_KEYBOARD = 1, USC_SUPPORT_MOUSE = 2, USC_SUPPORT_HEADSET = 4,
    USC_SUPPORT_MOUSEPAD = 8, USC_SUPPORT_KEYPAD = 16, USC_SUPPORT_LINK = 32,
    USC_SUPPORT_ALL = 63
};

// IsConnected takes a USC_DEVICE_* selector and writes the visible count.
// QueryDevice writes both fields and reports a count for the specified model.
typedef struct USC_DeviceInfo {
    uint32_t type;
    uint32_t connected;
} USC_DeviceInfo;

enum {
    USC_DEVICE_KEYBOARD = 1, USC_DEVICE_MOUSE = 2, USC_DEVICE_HEADSET = 3,
    USC_DEVICE_MOUSEPAD = 4, USC_DEVICE_KEYPAD = 5,
    USC_DEVICE_SYSTEM = 6, USC_DEVICE_SPEAKER = 7,
    USC_DEVICE_ACCESSORY = 8, USC_DEVICE_LINK = USC_DEVICE_ACCESSORY,
    USC_DEVICE_ALL = 255
};

// NONE accepts NULL. Class STATIC uses a single uint32_t except legacy mouse
// STATIC. CUSTOM inputs are contiguous row-major arrays of uint32_t.
enum {
    USC_NONE = 0,
    USC_KEYBOARD_BREATHING = 1, USC_KEYBOARD_CUSTOM = 2, USC_KEYBOARD_REACTIVE = 3,
    USC_KEYBOARD_STATIC = 4,
    USC_KEYBOARD_SPECTRUMCYCLING = 5, USC_KEYBOARD_WAVE = 6,
    USC_KEYBOARD_CUSTOM_KEY = 8, USC_KEYBOARD_CUSTOM2 = 9,
    USC_MOUSE_BLINKING = 1, USC_MOUSE_BREATHING = 2, USC_MOUSE_CUSTOM = 3,
    USC_MOUSE_REACTIVE = 4, USC_MOUSE_SPECTRUMCYCLING = 5, USC_MOUSE_STATIC = 6, USC_MOUSE_WAVE = 7,
    USC_MOUSE_CUSTOM2 = 8, USC_MOUSE_STATIC2 = 9,
    USC_HEADSET_STATIC = 1, USC_HEADSET_BREATHING = 2,
    USC_HEADSET_SPECTRUMCYCLING = 3, USC_HEADSET_CUSTOM = 4,
    USC_MOUSEPAD_BREATHING = 1, USC_MOUSEPAD_CUSTOM = 2, USC_MOUSEPAD_SPECTRUMCYCLING = 3,
    USC_MOUSEPAD_STATIC = 4, USC_MOUSEPAD_WAVE = 5, USC_MOUSEPAD_CUSTOM2 = 6,
    USC_KEYPAD_BREATHING = 1, USC_KEYPAD_CUSTOM = 2, USC_KEYPAD_REACTIVE = 3, USC_KEYPAD_SPECTRUMCYCLING = 4,
    USC_KEYPAD_STATIC = 5, USC_KEYPAD_WAVE = 6,
    USC_LINK_CUSTOM = 1, USC_LINK_STATIC = 2,
    USC_GENERIC_REACTIVE = 5, USC_GENERIC_STATIC = 6, USC_GENERIC_CUSTOM = 7
};

typedef struct USC_KeyboardKeys {
    uint32_t color[6][22];
    uint32_t key[6][22]; // Bit 24 enables an override, including explicit black.
} USC_KeyboardKeys;

typedef struct USC_KeyboardExtended {
    uint32_t color[8][24];
    uint32_t key[6][22];
} USC_KeyboardExtended;

// Legacy mouse LED selectors are one-based. A partial effect needs a
// previous full mouse frame in this session when it is applied.
enum {
    USC_MOUSE_WHEEL = 1, USC_MOUSE_LOGO = 2, USC_MOUSE_BACKLIGHT = 3,
    USC_MOUSE_LEFT_1 = 4, USC_MOUSE_LEFT_7 = 10,
    USC_MOUSE_RIGHT_1 = 11, USC_MOUSE_RIGHT_7 = 17, USC_MOUSE_ALL_LEDS = 0xffff,
    USC_LEFT_TO_RIGHT = 1, USC_RIGHT_TO_LEFT = 2,
    USC_MOUSE_FRONT_TO_BACK = 0, USC_MOUSE_BACK_TO_FRONT = 1
};

typedef struct USC_MouseStatic {
    uint32_t led;
    uint32_t color;
} USC_MouseStatic;

typedef struct USC_Breathing {
    uint32_t type; // 1 = two colors, 2 = random
    uint32_t color1;
    uint32_t color2;
} USC_Breathing;

typedef struct USC_MouseBreathing {
    uint32_t led;
    uint32_t type; // 1 = single color, 2 = two colors, 3 = random
    uint32_t color1;
    uint32_t color2;
} USC_MouseBreathing;

// Foreground response only. The user must choose the controls and exact
// output and authorize this session in UnSynapsed. No input is returned.
enum { USC_DURATION_SHORT = 1, USC_DURATION_MEDIUM = 2, USC_DURATION_LONG = 3 };
typedef struct USC_Reactive { // Keyboard and keypad
    uint32_t duration;
    uint32_t color;
} USC_Reactive;

typedef struct USC_MouseReactive {
    uint32_t led;
    uint32_t duration;
    uint32_t color;
} USC_MouseReactive;

// For model GUIDs, initialize size to sizeof(the whole struct) and param to
// zero. The virtual Desktop GUID instead takes uint32_t or uint32_t[19][37].
typedef struct USC_GenericReactive {
    size_t size;
    uint32_t param;
    uint32_t duration;
    uint32_t color;
} USC_GenericReactive;

typedef struct USC_GenericStatic {
    size_t size;
    uint32_t param;
    uint32_t color;
} USC_GenericStatic;

typedef struct USC_GenericCustom {
    size_t size;
    uint32_t param;
    uint32_t color[30][30];
} USC_GenericCustom;

#pragma pack(pop)

// Core functions return a Win32-style status. Zero is success. Call UnInit
// after every successful initialization, before unloading the library.
USC_API USC_Result USC_CALL Init(void);
USC_API USC_Result USC_CALL InitSDK(const USC_AppInfo* app);
USC_API USC_Result USC_CALL UnInit(void);
USC_API USC_Result USC_CALL IsActive(USC_Bool* active);
USC_API USC_Result USC_CALL IsConnected(USC_DeviceInfo* device);
USC_API USC_Result USC_CALL QueryDevice(USC_Guid device, USC_DeviceInfo* info);
// An empty UTF-16 string stops haptics only and leaves lighting unchanged.
// This lighting client acknowledges it locally. NULL is invalid.
USC_API USC_Result USC_CALL SetEventName(const USC_Char* name);

// A null output ID applies immediately. A non-null ID stores an effect for
// SetEffect. IDs are valid only until DeleteEffect or UnInit.
USC_API USC_Result USC_CALL CreateEffect(USC_Guid device, int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL CreateKeyboardEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL CreateMouseEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL CreateHeadsetEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL CreateMousepadEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL CreateKeypadEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL CreateChromaLinkEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL SetEffect(USC_Guid id);
USC_API USC_Result USC_CALL DeleteEffect(USC_Guid id);

// Windows only. Register one of your own windows and unregister it before
// destruction. lParam is a 0/1 flag. wParam identifies the flag below.
// On other platforms use IsActive and IsConnected for polling.
#ifdef _WIN32
enum {
    USC_WM_CHROMA_EVENT = WM_APP + 0x2000,
    USC_EVENT_SUPPORT = 1, USC_EVENT_ACCESS = 2, USC_EVENT_ENABLED = 3
};
#endif
USC_API USC_Result USC_CALL RegisterEventNotification(USC_Window window);
USC_API USC_Result USC_CALL UnregisterEventNotification(void);

// The Unicode PluginCore entry points share the same session and layouts.
// Diagnostics run synchronously on the caller, never on the render worker.
// Clear the callback with NULL before releasing it.
typedef void (USC_CALL *USC_LogCallback)(const USC_Char* message);
USC_API void USC_CALL PluginSetLogDelegate(USC_LogCallback callback);
// After initialization, opt in to sending non-file names used in
// PluginPlayAnimationName to the local event library. Off by default.
USC_API void USC_CALL PluginUseForwardChromaEvents(bool enabled);

USC_API USC_Result USC_CALL PluginCoreInit(void);
USC_API USC_Result USC_CALL PluginCoreInitSDK(const USC_AppInfo* app);
USC_API USC_Result USC_CALL PluginCoreUnInit(void);
USC_API USC_Result USC_CALL PluginCoreIsActive(USC_Bool* active);
USC_API USC_Result USC_CALL PluginCoreIsConnected(USC_DeviceInfo* info);
USC_API USC_Result USC_CALL PluginCoreSetEventName(const USC_Char* name);
USC_API USC_Result USC_CALL PluginCoreQueryDevice(USC_Guid device, USC_DeviceInfo* info);
USC_API USC_Result USC_CALL PluginCoreCreateEffect(USC_Guid device, int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL PluginCoreCreateKeyboardEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL PluginCoreCreateMouseEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL PluginCoreCreateHeadsetEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL PluginCoreCreateMousepadEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL PluginCoreCreateKeypadEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL PluginCoreCreateChromaLinkEffect(int effect, const void* data, USC_Guid* id);
USC_API USC_Result USC_CALL PluginCoreSetEffect(USC_Guid id);
USC_API USC_Result USC_CALL PluginCoreDeleteEffect(USC_Guid id);

// Plugin device selectors differ from both the support mask and DeviceInfo.
enum {
    USC_1D = 0, USC_2D = 1,
    USC_1D_LINK = 0, USC_1D_HEADSET = 1, USC_1D_MOUSEPAD = 2,
    USC_2D_KEYBOARD = 0, USC_2D_KEYPAD = 1, USC_2D_MOUSE = 2, USC_2D_KEYBOARD_EXTENDED = 3
};

USC_API USC_Result USC_CALL PluginInit(void);
USC_API USC_Result USC_CALL PluginInitSDK(const USC_AppInfo* app);
// Returns 0 on success and -1 on failure. UnInit and
// PluginCoreUnInit retain the full core status codes.
USC_API USC_Result USC_CALL PluginUninit(void);
// Local session status. Returns USC_SUCCESS while initialized,
// USC_NOT_VALID_STATE outside a session, or USC_SERVICE_NOT_ACTIVE
// after transport loss. No external library discovery or initialization.
USC_API USC_Result USC_CALL PluginGetLibraryLoadedState(void);
USC_API double USC_CALL PluginGetLibraryLoadedStateD(void);
USC_API bool USC_CALL PluginIsInitialized(void);
USC_API bool USC_CALL PluginIsPlatformSupported(void);
USC_API int USC_CALL PluginGetRGB(int red, int green, int blue);

// Scripting adapters for hosts that represent numeric values as doubles.
// Boolean inputs take 0 or 1. Indices are exact integers. Void operations
// report 0 for dispatch and -1 for conversion failure. Set2DColorNameD
// accepts a flat row-major index. GetKeyColorD resolves a name, not an ID.
// SubtractThresholdColorsMinMaxRGBNameD retains its published integer ABI.
USC_API double USC_CALL PluginAddNonZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginAddNonZeroAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset);
USC_API double USC_CALL PluginAddNonZeroAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset);
USC_API double USC_CALL PluginAddNonZeroTargetAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginAddNonZeroTargetAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset);
USC_API double USC_CALL PluginAddNonZeroTargetAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset);
USC_API double USC_CALL PluginAppendAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginCloseAnimationD(double id);
USC_API double USC_CALL PluginCloseAnimationNameD(const USC_Char* name);
USC_API double USC_CALL PluginCloseCompositeD(const USC_Char* name);
USC_API double USC_CALL PluginCopyAnimationNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation);
USC_API double USC_CALL PluginCopyBlueChannelAllFramesNameD(const USC_Char* name, double redIntensity,
        double greenIntensity);
USC_API double USC_CALL PluginCopyGreenChannelAllFramesNameD(const USC_Char* name, double redIntensity,
        double blueIntensity);
USC_API double USC_CALL PluginCopyKeyColorAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double key);
USC_API double USC_CALL PluginCopyKeyColorAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double key, double offset);
USC_API double USC_CALL PluginCopyKeyColorNameD(const USC_Char* sourceAnimation, const USC_Char* targetAnimation,
        double frame, double key);
USC_API double USC_CALL PluginCopyNonZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginCopyNonZeroAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset);
USC_API double USC_CALL PluginCopyNonZeroAllKeysNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame);
USC_API double USC_CALL PluginCopyNonZeroAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset);
USC_API double USC_CALL PluginCopyNonZeroKeyColorNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double key);
USC_API double USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset);
USC_API double USC_CALL PluginCopyNonZeroTargetAllKeysNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame);
USC_API double USC_CALL PluginCopyNonZeroTargetAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset);
USC_API double USC_CALL PluginCopyNonZeroTargetZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginCopyRedChannelAllFramesNameD(const USC_Char* name, double greenIntensity,
        double blueIntensity);
USC_API double USC_CALL PluginCopyZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginCopyZeroAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset);
USC_API double USC_CALL PluginCopyZeroKeyColorNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double key);
USC_API double USC_CALL PluginCopyZeroTargetAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginDuplicateFirstFrameNameD(const USC_Char* name, double count);
USC_API double USC_CALL PluginDuplicateFramesNameD(const USC_Char* name);
USC_API double USC_CALL PluginDuplicateMirrorFramesNameD(const USC_Char* name);
USC_API double USC_CALL PluginFadeEndFramesNameD(const USC_Char* name, double fade);
USC_API double USC_CALL PluginFadeStartFramesNameD(const USC_Char* name, double fade);
USC_API double USC_CALL PluginFillColorAllFramesNameD(const USC_Char* name, double color);
USC_API double USC_CALL PluginFillColorAllFramesRGBNameD(const USC_Char* name, double red, double green,
        double blue);
USC_API double USC_CALL PluginFillColorNameD(const USC_Char* name, double frame, double color);
USC_API double USC_CALL PluginFillColorRGBNameD(const USC_Char* name, double frame, double red, double green,
        double blue);
USC_API double USC_CALL PluginFillNonZeroColorAllFramesNameD(const USC_Char* name, double color);
USC_API double USC_CALL PluginFillNonZeroColorAllFramesRGBNameD(const USC_Char* name, double red, double green,
        double blue);
USC_API double USC_CALL PluginFillNonZeroColorNameD(const USC_Char* name, double frame, double color);
USC_API double USC_CALL PluginFillNonZeroColorRGBNameD(const USC_Char* name, double frame, double red,
        double green, double blue);
USC_API double USC_CALL PluginFillRandomColorsAllFramesNameD(const USC_Char* name);
USC_API double USC_CALL PluginFillRandomColorsBlackAndWhiteAllFramesNameD(const USC_Char* name);
USC_API double USC_CALL PluginFillRandomColorsBlackAndWhiteNameD(const USC_Char* name, double frame);
USC_API double USC_CALL PluginFillRandomColorsNameD(const USC_Char* name, double frame);
USC_API double USC_CALL PluginFillThresholdColorsAllFramesNameD(const USC_Char* name, double threshold,
        double color);
USC_API double USC_CALL PluginFillThresholdColorsAllFramesRGBNameD(const USC_Char* name, double threshold,
        double red, double green, double blue);
USC_API double USC_CALL PluginFillThresholdColorsMinMaxAllFramesRGBNameD(const USC_Char* name, double minThreshold,
        double minRed, double minGreen, double minBlue, double maxThreshold, double maxRed, double maxGreen,
        double maxBlue);
USC_API double USC_CALL PluginFillThresholdColorsMinMaxRGBNameD(const USC_Char* name, double frame,
        double minThreshold, double minRed, double minGreen, double minBlue, double maxThreshold, double maxRed,
        double maxGreen, double maxBlue);
USC_API double USC_CALL PluginFillThresholdColorsNameD(const USC_Char* name, double frame, double threshold,
        double color);
USC_API double USC_CALL PluginFillThresholdColorsRGBNameD(const USC_Char* name, double frame, double threshold,
        double red, double green, double blue);
USC_API double USC_CALL PluginFillThresholdRGBColorsAllFramesRGBNameD(const USC_Char* name, double redThreshold,
        double greenThreshold, double blueThreshold, double red, double green, double blue);
USC_API double USC_CALL PluginFillThresholdRGBColorsRGBNameD(const USC_Char* name, double frame,
        double redThreshold, double greenThreshold, double blueThreshold, double red, double green, double blue);
USC_API double USC_CALL PluginFillZeroColorAllFramesNameD(const USC_Char* name, double color);
USC_API double USC_CALL PluginFillZeroColorAllFramesRGBNameD(const USC_Char* name, double red, double green,
        double blue);
USC_API double USC_CALL PluginFillZeroColorNameD(const USC_Char* name, double frame, double color);
USC_API double USC_CALL PluginFillZeroColorRGBNameD(const USC_Char* name, double frame, double red, double green,
        double blue);
USC_API double USC_CALL PluginGet1DColorNameD(const USC_Char* name, double frame, double led);
USC_API double USC_CALL PluginGet2DColorNameD(const USC_Char* name, double frame, double row, double column);
USC_API double USC_CALL PluginGetAnimationD(const USC_Char* name);
USC_API double USC_CALL PluginGetCurrentFrameNameD(const USC_Char* name);
USC_API double USC_CALL PluginGetDeviceNameD(const USC_Char* name);
USC_API double USC_CALL PluginGetDeviceTypeNameD(const USC_Char* name);
USC_API double USC_CALL PluginGetFrameCountNameD(const USC_Char* name);
USC_API double USC_CALL PluginGetKeyColorD(const USC_Char* name, double frame, double key);
USC_API double USC_CALL PluginGetMaxColumnD(double device);
USC_API double USC_CALL PluginGetMaxLedsD(double device);
USC_API double USC_CALL PluginGetMaxRowD(double device);
USC_API double USC_CALL PluginGetRGBD(double red, double green, double blue);
USC_API double USC_CALL PluginHasAnimationLoopNameD(const USC_Char* name);
USC_API double USC_CALL PluginInitD(void);
USC_API double USC_CALL PluginInsertDelayNameD(const USC_Char* name, double frame, double delay);
USC_API double USC_CALL PluginInsertFrameNameD(const USC_Char* name, double sourceFrame, double targetFrame);
USC_API double USC_CALL PluginInvertColorsAllFramesNameD(const USC_Char* name);
USC_API double USC_CALL PluginInvertColorsNameD(const USC_Char* name, double frame);
USC_API double USC_CALL PluginIsAnimationPausedNameD(const USC_Char* name);
USC_API double USC_CALL PluginIsInitializedD(void);
USC_API double USC_CALL PluginIsPlatformSupportedD(void);
USC_API double USC_CALL PluginIsPlayingD(double id);
USC_API double USC_CALL PluginIsPlayingNameD(const USC_Char* name);
USC_API double USC_CALL PluginIsPlayingTypeD(double deviceType, double device);
USC_API double USC_CALL PluginLoadAnimationD(double id);
USC_API double USC_CALL PluginMakeBlankFramesNameD(const USC_Char* name, double count, double seconds,
        double color);
USC_API double USC_CALL PluginMakeBlankFramesRandomBlackAndWhiteNameD(const USC_Char* name, double count,
        double seconds);
USC_API double USC_CALL PluginMakeBlankFramesRandomNameD(const USC_Char* name, double count, double seconds);
USC_API double USC_CALL PluginMakeBlankFramesRGBNameD(const USC_Char* name, double count, double seconds,
        double red, double green, double blue);
USC_API double USC_CALL PluginMultiplyColorLerpAllFramesNameD(const USC_Char* name, double color1, double color2);
USC_API double USC_CALL PluginMultiplyIntensityAllFramesNameD(const USC_Char* name, double intensity);
USC_API double USC_CALL PluginMultiplyIntensityAllFramesRGBNameD(const USC_Char* name, double red, double green,
        double blue);
USC_API double USC_CALL PluginMultiplyIntensityColorAllFramesNameD(const USC_Char* name, double color);
USC_API double USC_CALL PluginMultiplyIntensityColorNameD(const USC_Char* name, double frame, double color);
USC_API double USC_CALL PluginMultiplyIntensityNameD(const USC_Char* name, double frame, double intensity);
USC_API double USC_CALL PluginMultiplyIntensityRGBNameD(const USC_Char* name, double frame, double red,
        double green, double blue);
USC_API double USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesNameD(const USC_Char* name, double color1,
        double color2);
USC_API double USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesRGBNameD(const USC_Char* name, double red1,
        double green1, double blue1, double red2, double green2, double blue2);
USC_API double USC_CALL PluginMultiplyTargetColorLerpAllFramesNameD(const USC_Char* name, double color1,
        double color2);
USC_API double USC_CALL PluginMultiplyTargetColorLerpAllFramesRGBNameD(const USC_Char* name, double red1,
        double green1, double blue1, double red2, double green2, double blue2);
USC_API double USC_CALL PluginOffsetColorsAllFramesNameD(const USC_Char* name, double red, double green,
        double blue);
USC_API double USC_CALL PluginOffsetColorsNameD(const USC_Char* name, double frame, double red, double green,
        double blue);
USC_API double USC_CALL PluginOffsetNonZeroColorsAllFramesNameD(const USC_Char* name, double red, double green,
        double blue);
USC_API double USC_CALL PluginOffsetNonZeroColorsNameD(const USC_Char* name, double frame, double red,
        double green, double blue);
USC_API double USC_CALL PluginOpenAnimationD(const USC_Char* name);
USC_API double USC_CALL PluginOverrideFrameDurationD(double id, double seconds);
USC_API double USC_CALL PluginPauseAnimationNameD(const USC_Char* name);
USC_API double USC_CALL PluginPlayAnimationD(double id);
USC_API double USC_CALL PluginPlayAnimationFrameNameD(const USC_Char* name, double frame, double loop);
USC_API double USC_CALL PluginPlayAnimationNameD(const USC_Char* name, double loop);
USC_API double USC_CALL PluginPlayCompositeD(const USC_Char* name, double loop);
USC_API double USC_CALL PluginPreviewFrameD(double id, double frame);
USC_API double USC_CALL PluginReduceFramesNameD(const USC_Char* name, double n);
USC_API double USC_CALL PluginResumeAnimationNameD(const USC_Char* name, double loop);
USC_API double USC_CALL PluginReverseAllFramesNameD(const USC_Char* name);
USC_API double USC_CALL PluginSet1DColorNameD(const USC_Char* name, double frame, double led, double color);
USC_API double USC_CALL PluginSet2DColorNameD(const USC_Char* name, double frame, double rowColumnIndex,
        double color);
USC_API double USC_CALL PluginSetChromaCustomColorAllFramesNameD(const USC_Char* name);
USC_API double USC_CALL PluginSetChromaCustomFlagNameD(const USC_Char* name, double flag);
USC_API double USC_CALL PluginSetCurrentFrameNameD(const USC_Char* name, double frame);
USC_API double USC_CALL PluginSetKeyColorAllFramesNameD(const USC_Char* name, double key, double color);
USC_API double USC_CALL PluginSetKeyColorAllFramesRGBNameD(const USC_Char* name, double key, double red,
        double green, double blue);
USC_API double USC_CALL PluginSetKeyColorNameD(const USC_Char* name, double frame, double key, double color);
USC_API double USC_CALL PluginSetKeyColorRGBNameD(const USC_Char* name, double frame, double key, double red,
        double green, double blue);
USC_API double USC_CALL PluginSetKeyNonZeroColorNameD(const USC_Char* name, double frame, double key, double color);
USC_API double USC_CALL PluginSetKeyNonZeroColorRGBNameD(const USC_Char* name, double frame, double key,
        double red, double green, double blue);
USC_API double USC_CALL PluginSetKeyZeroColorNameD(const USC_Char* name, double frame, double key, double color);
USC_API double USC_CALL PluginSetKeyZeroColorRGBNameD(const USC_Char* name, double frame, double key, double red,
        double green, double blue);
USC_API double USC_CALL PluginStaticColorD(double deviceType, double device, double color);
USC_API double USC_CALL PluginStopAnimationD(double id);
USC_API double USC_CALL PluginStopAnimationNameD(const USC_Char* name);
USC_API double USC_CALL PluginStopAnimationTypeD(double deviceType, double device);
USC_API double USC_CALL PluginStopCompositeD(const USC_Char* name);
USC_API double USC_CALL PluginSubtractNonZeroAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginSubtractNonZeroAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset);
USC_API double USC_CALL PluginSubtractNonZeroAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset);
USC_API double USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation);
USC_API double USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double offset);
USC_API double USC_CALL PluginSubtractNonZeroTargetAllKeysOffsetNameD(const USC_Char* sourceAnimation,
        const USC_Char* targetAnimation, double frame, double offset);
USC_API double USC_CALL PluginSubtractThresholdColorsMinMaxAllFramesRGBNameD(const USC_Char* name,
        double minThreshold, double minRed, double minGreen, double minBlue, double maxThreshold, double maxRed,
        double maxGreen, double maxBlue);
USC_API double USC_CALL PluginSubtractThresholdColorsMinMaxRGBNameD(const USC_Char* name, int frame,
        int minThreshold, int minRed, int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen,
        int maxBlue);
USC_API double USC_CALL PluginTrimEndFramesNameD(const USC_Char* name, double lastFrameId);
USC_API double USC_CALL PluginTrimFrameNameD(const USC_Char* name, double frame);
USC_API double USC_CALL PluginTrimStartFramesNameD(const USC_Char* name, double numberOfFrames);
USC_API double USC_CALL PluginUninitD(void);
USC_API double USC_CALL PluginUnloadAnimationD(double id);

// Packed color math, frame masks, recoloring and conditional key overrides.
// RGB components are 0..255. Custom keyboard flags apply to 6 x 22 keys.
USC_API int USC_CALL PluginAddColor(int color1, int color2);
USC_API void USC_CALL PluginCopyBlueChannelAllFrames(int id, float redIntensity, float greenIntensity);
USC_API void USC_CALL PluginCopyBlueChannelAllFramesName(const USC_Char* name, float redIntensity,
        float greenIntensity);
USC_API void USC_CALL PluginCopyGreenChannelAllFrames(int id, float redIntensity, float blueIntensity);
USC_API void USC_CALL PluginCopyGreenChannelAllFramesName(const USC_Char* name, float redIntensity,
        float blueIntensity);
USC_API void USC_CALL PluginCopyRedChannelAllFrames(int id, float greenIntensity, float blueIntensity);
USC_API void USC_CALL PluginCopyRedChannelAllFramesName(const USC_Char* name, float greenIntensity,
        float blueIntensity);
USC_API void USC_CALL PluginFillColorAllFramesRGB(int id, int red, int green, int blue);
USC_API void USC_CALL PluginFillColorAllFramesRGBName(const USC_Char* name, int red, int green, int blue);
USC_API void USC_CALL PluginFillColorRGB(int id, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginFillColorRGBName(const USC_Char* name, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginFillNonZeroColor(int id, int frame, int color);
USC_API void USC_CALL PluginFillNonZeroColorAllFrames(int id, int color);
USC_API void USC_CALL PluginFillNonZeroColorAllFramesName(const USC_Char* name, int color);
USC_API void USC_CALL PluginFillNonZeroColorAllFramesRGB(int id, int red, int green, int blue);
USC_API void USC_CALL PluginFillNonZeroColorAllFramesRGBName(const USC_Char* name, int red, int green, int blue);
USC_API void USC_CALL PluginFillNonZeroColorName(const USC_Char* name, int frame, int color);
USC_API void USC_CALL PluginFillNonZeroColorRGB(int id, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginFillNonZeroColorRGBName(const USC_Char* name, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginFillRandomColors(int id, int frame);
USC_API void USC_CALL PluginFillRandomColorsAllFrames(int id);
USC_API void USC_CALL PluginFillRandomColorsAllFramesName(const USC_Char* name);
USC_API void USC_CALL PluginFillRandomColorsBlackAndWhite(int id, int frame);
USC_API void USC_CALL PluginFillRandomColorsBlackAndWhiteAllFrames(int id);
USC_API void USC_CALL PluginFillRandomColorsBlackAndWhiteAllFramesName(const USC_Char* name);
USC_API void USC_CALL PluginFillRandomColorsBlackAndWhiteName(const USC_Char* name, int frame);
USC_API void USC_CALL PluginFillRandomColorsName(const USC_Char* name, int frame);
USC_API void USC_CALL PluginFillThresholdColors(int id, int frame, int threshold, int color);
USC_API void USC_CALL PluginFillThresholdColorsAllFrames(int id, int threshold, int color);
USC_API void USC_CALL PluginFillThresholdColorsAllFramesName(const USC_Char* name, int threshold, int color);
USC_API void USC_CALL PluginFillThresholdColorsAllFramesRGB(int id, int threshold, int red, int green, int blue);
USC_API void USC_CALL PluginFillThresholdColorsAllFramesRGBName(const USC_Char* name, int threshold, int red,
        int green, int blue);
USC_API void USC_CALL PluginFillThresholdColorsMinMaxAllFramesRGB(int id, int minThreshold, int minRed,
        int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue);
USC_API void USC_CALL PluginFillThresholdColorsMinMaxAllFramesRGBName(const USC_Char* name, int minThreshold,
        int minRed, int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue);
USC_API void USC_CALL PluginFillThresholdColorsMinMaxRGB(int id, int frame, int minThreshold, int minRed,
        int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue);
USC_API void USC_CALL PluginFillThresholdColorsMinMaxRGBName(const USC_Char* name, int frame, int minThreshold,
        int minRed, int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue);
USC_API void USC_CALL PluginFillThresholdColorsName(const USC_Char* name, int frame, int threshold, int color);
USC_API void USC_CALL PluginFillThresholdColorsRGB(int id, int frame, int threshold, int red, int green, int blue);
USC_API void USC_CALL PluginFillThresholdColorsRGBName(const USC_Char* name, int frame, int threshold, int red,
        int green, int blue);
USC_API void USC_CALL PluginFillThresholdRGBColorsAllFramesRGB(int id, int redThreshold, int greenThreshold,
        int blueThreshold, int red, int green, int blue);
USC_API void USC_CALL PluginFillThresholdRGBColorsAllFramesRGBName(const USC_Char* name, int redThreshold,
        int greenThreshold, int blueThreshold, int red, int green, int blue);
USC_API void USC_CALL PluginFillThresholdRGBColorsRGB(int id, int frame, int redThreshold, int greenThreshold,
        int blueThreshold, int red, int green, int blue);
USC_API void USC_CALL PluginFillThresholdRGBColorsRGBName(const USC_Char* name, int frame, int redThreshold,
        int greenThreshold, int blueThreshold, int red, int green, int blue);
USC_API void USC_CALL PluginFillZeroColor(int id, int frame, int color);
USC_API void USC_CALL PluginFillZeroColorAllFrames(int id, int color);
USC_API void USC_CALL PluginFillZeroColorAllFramesName(const USC_Char* name, int color);
USC_API void USC_CALL PluginFillZeroColorAllFramesRGB(int id, int red, int green, int blue);
USC_API void USC_CALL PluginFillZeroColorAllFramesRGBName(const USC_Char* name, int red, int green, int blue);
USC_API void USC_CALL PluginFillZeroColorName(const USC_Char* name, int frame, int color);
USC_API void USC_CALL PluginFillZeroColorRGB(int id, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginFillZeroColorRGBName(const USC_Char* name, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginInvertColors(int id, int frame);
USC_API void USC_CALL PluginInvertColorsAllFrames(int id);
USC_API void USC_CALL PluginInvertColorsAllFramesName(const USC_Char* name);
USC_API void USC_CALL PluginInvertColorsName(const USC_Char* name, int frame);
USC_API float USC_CALL PluginLerp(float start, float end, float amt);
USC_API int USC_CALL PluginLerpColor(int from, int to, float t);
USC_API void USC_CALL PluginMakeBlankFramesRandom(int id, int count, float seconds);
USC_API void USC_CALL PluginMakeBlankFramesRandomBlackAndWhite(int id, int count, float seconds);
USC_API void USC_CALL PluginMakeBlankFramesRandomBlackAndWhiteName(const USC_Char* name, int count, float seconds);
USC_API void USC_CALL PluginMakeBlankFramesRandomName(const USC_Char* name, int count, float seconds);
USC_API void USC_CALL PluginMakeBlankFramesRGB(int id, int count, float seconds, int red, int green, int blue);
USC_API void USC_CALL PluginMakeBlankFramesRGBName(const USC_Char* name, int count, float seconds, int red,
        int green, int blue);
USC_API void USC_CALL PluginMultiplyColorLerpAllFrames(int id, int color1, int color2);
USC_API void USC_CALL PluginMultiplyColorLerpAllFramesName(const USC_Char* name, int color1, int color2);
USC_API void USC_CALL PluginMultiplyIntensity(int id, int frame, float intensity);
USC_API void USC_CALL PluginMultiplyIntensityAllFrames(int id, float intensity);
USC_API void USC_CALL PluginMultiplyIntensityAllFramesName(const USC_Char* name, float intensity);
USC_API void USC_CALL PluginMultiplyIntensityAllFramesRGB(int id, int red, int green, int blue);
USC_API void USC_CALL PluginMultiplyIntensityAllFramesRGBName(const USC_Char* name, int red, int green, int blue);
USC_API void USC_CALL PluginMultiplyIntensityColor(int id, int frame, int color);
USC_API void USC_CALL PluginMultiplyIntensityColorAllFrames(int id, int color);
USC_API void USC_CALL PluginMultiplyIntensityColorAllFramesName(const USC_Char* name, int color);
USC_API void USC_CALL PluginMultiplyIntensityColorName(const USC_Char* name, int frame, int color);
USC_API void USC_CALL PluginMultiplyIntensityName(const USC_Char* name, int frame, float intensity);
USC_API void USC_CALL PluginMultiplyIntensityRGB(int id, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginMultiplyIntensityRGBName(const USC_Char* name, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginMultiplyNonZeroTargetColorLerp(int id, int frame, int color1, int color2);
USC_API void USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFrames(int id, int color1, int color2);
USC_API void USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesName(const USC_Char* name, int color1,
        int color2);
USC_API void USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesRGB(int id, int red1, int green1, int blue1,
        int red2, int green2, int blue2);
USC_API void USC_CALL PluginMultiplyNonZeroTargetColorLerpAllFramesRGBName(const USC_Char* name, int red1,
        int green1, int blue1, int red2, int green2, int blue2);
USC_API void USC_CALL PluginMultiplyTargetColorLerp(int id, int frame, int color1, int color2);
USC_API void USC_CALL PluginMultiplyTargetColorLerpAllFrames(int id, int color1, int color2);
USC_API void USC_CALL PluginMultiplyTargetColorLerpAllFramesName(const USC_Char* name, int color1, int color2);
USC_API void USC_CALL PluginMultiplyTargetColorLerpAllFramesRGB(int id, int red1, int green1, int blue1, int red2,
        int green2, int blue2);
USC_API void USC_CALL PluginMultiplyTargetColorLerpAllFramesRGBName(const USC_Char* name, int red1, int green1,
        int blue1, int red2, int green2, int blue2);
USC_API void USC_CALL PluginMultiplyTargetColorLerpName(const USC_Char* name, int frame, int color1, int color2);
USC_API void USC_CALL PluginOffsetColors(int id, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginOffsetColorsAllFrames(int id, int red, int green, int blue);
USC_API void USC_CALL PluginOffsetColorsAllFramesName(const USC_Char* name, int red, int green, int blue);
USC_API void USC_CALL PluginOffsetColorsName(const USC_Char* name, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginOffsetNonZeroColors(int id, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginOffsetNonZeroColorsAllFrames(int id, int red, int green, int blue);
USC_API void USC_CALL PluginOffsetNonZeroColorsAllFramesName(const USC_Char* name, int red, int green, int blue);
USC_API void USC_CALL PluginOffsetNonZeroColorsName(const USC_Char* name, int frame, int red, int green, int blue);
USC_API void USC_CALL PluginSetChromaCustomColorAllFrames(int id);
USC_API void USC_CALL PluginSetChromaCustomColorAllFramesName(const USC_Char* name);
USC_API void USC_CALL PluginSetChromaCustomFlag(int id, bool flag);
USC_API void USC_CALL PluginSetChromaCustomFlagName(const USC_Char* name, bool flag);
USC_API USC_Result USC_CALL PluginSetCustomColorFlag2D(int device, int* colors);
USC_API void USC_CALL PluginSetKeyColorAllFramesRGB(int id, int key, int red, int green, int blue);
USC_API void USC_CALL PluginSetKeyColorAllFramesRGBName(const USC_Char* name, int key, int red, int green,
        int blue);
USC_API void USC_CALL PluginSetKeyColorRGB(int id, int frame, int key, int red, int green, int blue);
USC_API void USC_CALL PluginSetKeyColorRGBName(const USC_Char* name, int frame, int key, int red, int green,
        int blue);
USC_API void USC_CALL PluginSetKeyNonZeroColor(int id, int frame, int key, int color);
USC_API void USC_CALL PluginSetKeyNonZeroColorName(const USC_Char* name, int frame, int key, int color);
USC_API void USC_CALL PluginSetKeyNonZeroColorRGB(int id, int frame, int key, int red, int green, int blue);
USC_API void USC_CALL PluginSetKeyNonZeroColorRGBName(const USC_Char* name, int frame, int key, int red, int green,
        int blue);
USC_API void USC_CALL PluginSetKeyRowColumnColorName(const USC_Char* name, int frame, int row, int column,
        int color);
USC_API void USC_CALL PluginSetKeysColorAllFramesRGB(int id, const int* keys, int key_count, int red, int green,
        int blue);
USC_API void USC_CALL PluginSetKeysColorAllFramesRGBName(const USC_Char* name, const int* keys, int key_count,
        int red, int green, int blue);
USC_API void USC_CALL PluginSetKeysColorRGB(int id, int frame, const int* keys, int key_count, int red, int green,
        int blue);
USC_API void USC_CALL PluginSetKeysColorRGBName(const USC_Char* name, int frame, const int* keys, int key_count,
        int red, int green, int blue);
USC_API void USC_CALL PluginSetKeysNonZeroColor(int id, int frame, const int* keys, int key_count, int color);
USC_API void USC_CALL PluginSetKeysNonZeroColorAllFrames(int id, const int* keys, int key_count, int color);
USC_API void USC_CALL PluginSetKeysNonZeroColorAllFramesName(const USC_Char* name, const int* keys, int key_count,
        int color);
USC_API void USC_CALL PluginSetKeysNonZeroColorName(const USC_Char* name, int frame, const int* keys,
        int key_count, int color);
USC_API void USC_CALL PluginSetKeysNonZeroColorRGB(int id, int frame, const int* keys, int key_count, int red,
        int green, int blue);
USC_API void USC_CALL PluginSetKeysNonZeroColorRGBName(const USC_Char* name, int frame, const int* keys,
        int key_count, int red, int green, int blue);
USC_API void USC_CALL PluginSetKeysZeroColor(int id, int frame, const int* keys, int key_count, int color);
USC_API void USC_CALL PluginSetKeysZeroColorAllFrames(int id, const int* keys, int key_count, int color);
USC_API void USC_CALL PluginSetKeysZeroColorAllFramesName(const USC_Char* name, const int* keys, int key_count,
        int color);
USC_API void USC_CALL PluginSetKeysZeroColorAllFramesRGB(int id, const int* keys, int key_count, int red,
        int green, int blue);
USC_API void USC_CALL PluginSetKeysZeroColorAllFramesRGBName(const USC_Char* name, const int* keys, int key_count,
        int red, int green, int blue);
USC_API void USC_CALL PluginSetKeysZeroColorName(const USC_Char* name, int frame, const int* keys, int key_count,
        int color);
USC_API void USC_CALL PluginSetKeysZeroColorRGB(int id, int frame, const int* keys, int key_count, int red,
        int green, int blue);
USC_API void USC_CALL PluginSetKeysZeroColorRGBName(const USC_Char* name, int frame, const int* keys,
        int key_count, int red, int green, int blue);
USC_API void USC_CALL PluginSetKeyZeroColor(int id, int frame, int key, int color);
USC_API void USC_CALL PluginSetKeyZeroColorName(const USC_Char* name, int frame, int key, int color);
USC_API void USC_CALL PluginSetKeyZeroColorRGB(int id, int frame, int key, int red, int green, int blue);
USC_API void USC_CALL PluginSetKeyZeroColorRGBName(const USC_Char* name, int frame, int key, int red, int green,
        int blue);
USC_API int USC_CALL PluginSubtractColor(int color1, int color2);
USC_API void USC_CALL PluginSubtractThresholdColorsMinMaxAllFramesRGB(int id, int minThreshold, int minRed,
        int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue);
USC_API void USC_CALL PluginSubtractThresholdColorsMinMaxAllFramesRGBName(const USC_Char* name, int minThreshold,
        int minRed, int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue);
USC_API void USC_CALL PluginSubtractThresholdColorsMinMaxRGB(int id, int frame, int minThreshold, int minRed,
        int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue);
USC_API void USC_CALL PluginSubtractThresholdColorsMinMaxRGBName(const USC_Char* name, int frame, int minThreshold,
        int minRed, int minGreen, int minBlue, int maxThreshold, int maxRed, int maxGreen, int maxBlue);
USC_API int USC_CALL PluginGetMaxLeds(int device);
USC_API int USC_CALL PluginGetMaxRow(int device);
USC_API int USC_CALL PluginGetMaxColumn(int device);
USC_API USC_Result USC_CALL PluginSetEffectCustom1D(int device, const int* colors);
USC_API USC_Result USC_CALL PluginSetEffectCustom2D(int device, const int* colors);
USC_API USC_Result USC_CALL PluginSetEffectKeyboardCustom2D(int device, const int* colors, const int* keys);
USC_API USC_Result USC_CALL PluginCreateEffect(USC_Guid device, int effect, const int* colors,
    int count, USC_Guid* id);
USC_API USC_Result USC_CALL PluginSetEffect(const USC_Guid* id);
USC_API USC_Result USC_CALL PluginDeleteEffect(const USC_Guid* id);
USC_API void USC_CALL PluginSetStaticColor(int type, int device, int color);
USC_API void USC_CALL PluginSetStaticColorAll(int color);
USC_API void USC_CALL PluginStaticColor(int type, int device, int color);
USC_API void USC_CALL PluginStaticColorAll(int color);
USC_API void USC_CALL PluginClearAnimationType(int type, int device);
USC_API void USC_CALL PluginClearAll(void);

// Open a local version 1 .chroma file, or pass a complete, bounded byte
// array. File paths and names are UTF-16 strings of 1 to 1023 code units
// followed by a NUL. A null name opens an anonymous byte array. The
// returned name lives until this thread's next name query, thread exit
// or library unload.
USC_API int USC_CALL PluginOpenAnimation(const USC_Char* path);
USC_API int USC_CALL USC_OpenAnimationBytes(const uint8_t* data, size_t byte_count, const USC_Char* name);
USC_API int USC_CALL PluginGetAnimation(const USC_Char* name);
USC_API const USC_Char* USC_CALL PluginGetAnimationName(int id);

// Open a copy in the host's editor after the user grants this session
// permission to send one animation. Only validated version 1 data is sent.
// The local UTF-16 .chroma path stays private and the file is never changed.
// Open returns 0 once accepted, or -1 on failure. AndPlay starts a preview
// in the editor. The query reports this session's editor only (D: 1 or 0).
USC_API int USC_CALL PluginOpenEditorDialog(const USC_Char* path);
USC_API double USC_CALL PluginOpenEditorDialogD(const USC_Char* path);
USC_API int USC_CALL PluginOpenEditorDialogAndPlay(const USC_Char* path);
USC_API double USC_CALL PluginOpenEditorDialogAndPlayD(const USC_Char* path);
USC_API bool USC_CALL PluginIsDialogOpen(void);
USC_API double USC_CALL PluginIsDialogOpenD(void);

// PluginOpenAnimation, PluginGetAnimation and PluginGetAnimationD reuse an
// exact open name, then attempt a local .chroma file. Named playback, load,
// preview and idle selection can also open a file. Other name calls look
// up an existing clip without opening any file.
USC_API void USC_CALL PluginCloseAnimationName(const USC_Char* name);
USC_API int USC_CALL PluginGetDeviceTypeName(const USC_Char* name);
USC_API int USC_CALL PluginGetDeviceName(const USC_Char* name);
USC_API int USC_CALL PluginGetFrameCountName(const USC_Char* name);
USC_API float USC_CALL PluginGetFrameDurationName(const USC_Char* name, int frame);
USC_API float USC_CALL PluginGetTotalDurationName(const USC_Char* name);
USC_API int USC_CALL PluginGetCurrentFrameName(const USC_Char* name);
USC_API void USC_CALL PluginSetCurrentFrameName(const USC_Char* name, int frame);
USC_API int USC_CALL PluginGetFrameName(const USC_Char* name, int frame, float* seconds, int* colors, int count,
    int* keys, int key_count);
USC_API void USC_CALL PluginLoadAnimationName(const USC_Char* name);
USC_API void USC_CALL PluginUnloadAnimationName(const USC_Char* name);
USC_API void USC_CALL PluginPlayAnimationName(const USC_Char* name, bool loop);
USC_API void USC_CALL PluginPlayAnimationFrameName(const USC_Char* name, int frame, bool loop);
USC_API void USC_CALL PluginPreviewFrameName(const USC_Char* name, int frame);
USC_API void USC_CALL PluginOverrideFrameDurationName(const USC_Char* name, float seconds);
USC_API bool USC_CALL PluginIsPlayingName(const USC_Char* name);
USC_API bool USC_CALL PluginHasAnimationLoopName(const USC_Char* name);
USC_API bool USC_CALL PluginIsAnimationPausedName(const USC_Char* name);
USC_API void USC_CALL PluginPauseAnimationName(const USC_Char* name);
USC_API void USC_CALL PluginResumeAnimationName(const USC_Char* name, bool loop);
USC_API void USC_CALL PluginStopAnimationName(const USC_Char* name);

// A composite name is a path prefix without the device suffix or extension.
// Load and play can open matching files. Stop, unload and close only inspect
// clips already open in this session.
USC_API void USC_CALL PluginLoadComposite(const USC_Char* name);
USC_API void USC_CALL PluginPlayComposite(const USC_Char* name, bool loop);
USC_API void USC_CALL PluginStopComposite(const USC_Char* name);
USC_API void USC_CALL PluginUnloadComposite(const USC_Char* name);
USC_API void USC_CALL PluginCloseComposite(const USC_Char* name);

// PluginUseIdleAnimation uses the combined EChromaSDKDeviceEnum. These
// values differ from the separate 1D and 2D selectors. Both keyboard
// layouts share one playback slot.
enum {
    USC_IDLE_LINK = 0, USC_IDLE_HEADSET = 1, USC_IDLE_KEYBOARD = 2,
    USC_IDLE_KEYPAD = 3, USC_IDLE_MOUSE = 4, USC_IDLE_MOUSEPAD = 5,
    USC_IDLE_KEYBOARD_EXTENDED = 6
};
USC_API void USC_CALL PluginSetIdleAnimation(int id);
USC_API void USC_CALL PluginSetIdleAnimationName(const USC_Char* path);
USC_API void USC_CALL PluginUseIdleAnimation(int device, bool flag);
USC_API void USC_CALL PluginUseIdleAnimations(bool flag);

// Editable animations. Frame indexes start at 0. Counts are numbers
// of colors, not bytes. A keyboard key plane always contains 132 entries.
// Explicit writes to trusted local .chroma paths. Only this clip's last
// unchanged export can be replaced. These return the clip ID or -1.
USC_API int USC_CALL PluginCreateAnimation(const USC_Char* name, int type, int device);
USC_API int USC_CALL PluginSaveAnimation(int id, const USC_Char* path);
USC_API int USC_CALL PluginSaveAnimationName(const USC_Char* source, const USC_Char* path);
USC_API int USC_CALL PluginCreateAnimationInMemory(int type, int device);
USC_API int USC_CALL PluginCloseAnimation(int id);
USC_API void USC_CALL PluginCloseAll(void);
USC_API int USC_CALL PluginResetAnimation(int id);
USC_API int USC_CALL PluginGetAnimationCount(void);
USC_API int USC_CALL PluginGetAnimationId(int index);
USC_API int USC_CALL PluginGetDeviceType(int id);
USC_API int USC_CALL PluginGetDevice(int id);
// A changed layout preserves the ID and name, stops playback, clears
// the idle assignment and resets to one blank 0.1-second frame.
USC_API int USC_CALL PluginSetDevice(int id, int type, int device);
USC_API int USC_CALL PluginGetFrameCount(int id);
USC_API float USC_CALL PluginGetFrameDuration(int id, int frame);
USC_API float USC_CALL PluginGetTotalDuration(int id);
USC_API int USC_CALL PluginGetCurrentFrame(int id);
USC_API void USC_CALL PluginSetCurrentFrame(int id, int frame);
USC_API int USC_CALL PluginAddFrame(int id, float seconds, const int* colors, int count);
USC_API int USC_CALL PluginUpdateFrame(int id, int frame, float seconds, const int* colors, int count,
    const int* keys, int key_count);
USC_API int USC_CALL PluginGetFrame(int id, int frame, float* seconds, int* colors, int count,
    int* keys, int key_count);
USC_API int USC_CALL PluginLoadAnimation(int id);
// Enabled by default. Prepare all frames before playback or idle assignment.
// When disabled, prepare frames on demand. Explicit loading still works.
// The name must identify an open animation.
USC_API void USC_CALL PluginUsePreloading(int id, bool flag);
USC_API void USC_CALL PluginUsePreloadingName(const USC_Char* name, bool flag);
USC_API int USC_CALL PluginUnloadAnimation(int id);
USC_API int USC_CALL PluginPlayAnimation(int id);
USC_API void USC_CALL PluginPlayAnimationLoop(int id, bool loop);
USC_API void USC_CALL PluginPlayAnimationFrame(int id, int frame, bool loop);
USC_API bool USC_CALL PluginIsPlaying(int id);
USC_API bool USC_CALL PluginIsPlayingType(int type, int device);
USC_API bool USC_CALL PluginHasAnimationLoop(int id);
USC_API bool USC_CALL PluginIsAnimationPaused(int id);
USC_API void USC_CALL PluginPauseAnimation(int id);
USC_API void USC_CALL PluginResumeAnimation(int id, bool loop);
USC_API int USC_CALL PluginStopAnimation(int id);
USC_API void USC_CALL PluginStopAnimationType(int type, int device);
USC_API void USC_CALL PluginStopAll(void);

// A successful preview displays one frame and stops playback on its class.
USC_API int USC_CALL PluginGetPlayingAnimationCount(void);
USC_API int USC_CALL PluginGetPlayingAnimationId(int index);
USC_API int USC_CALL PluginPreviewFrame(int id, int frame);
USC_API int USC_CALL PluginOverrideFrameDuration(int id, float seconds);

// Zero-based visual grid positions. Edits take effect on the next display.
USC_API int USC_CALL PluginGet1DColor(int id, int frame, int led);
USC_API int USC_CALL PluginGet2DColor(int id, int frame, int row, int column);
USC_API void USC_CALL PluginSet1DColor(int id, int frame, int led, int color);
USC_API void USC_CALL PluginSet2DColor(int id, int frame, int row, int column, int color);

// Keyboard RZKEY values encode (row << 8) | column in a 6 x 22 key plane.
// Key setters enable bit 24 even for black. Pass 0x00BBGGRR or 0x01BBGGRR.
USC_API int USC_CALL PluginGetKeyColor(int id, int frame, int rzkey);
USC_API void USC_CALL PluginSetKeyColor(int id, int frame, int rzkey, int color);
USC_API void USC_CALL PluginSetKeysColor(int id, int frame, const int* rzkeys, int count, int color);
USC_API void USC_CALL PluginSetKeyColorAllFrames(int id, int rzkey, int color);
USC_API void USC_CALL PluginSetKeysColorAllFrames(int id, const int* rzkeys, int count, int color);

// Copy the source into a stopped animation with a new ID. The target
// name is an in-memory label. A successful copy closes any previous
// animation with that name. Copying an animation onto itself is invalid.
USC_API int USC_CALL PluginCopyAnimation(int source, const USC_Char* target);
USC_API void USC_CALL PluginCopyAnimationName(const USC_Char* source, const USC_Char* target);

// Blank, insert and trim keep the ID and reset playback. Append requires
// identical layouts. A fill changes only the background color plane.
USC_API void USC_CALL PluginMakeBlankFrames(int id, int count, float seconds, int color);
USC_API void USC_CALL PluginMakeBlankFramesName(const USC_Char* name, int count, float seconds, int color);
USC_API void USC_CALL PluginInsertFrame(int id, int source_frame, int target_frame);
USC_API void USC_CALL PluginInsertFrameName(const USC_Char* name, int source_frame, int target_frame);
USC_API void USC_CALL PluginTrimFrame(int id, int frame);
USC_API void USC_CALL PluginTrimFrameName(const USC_Char* name, int frame);
USC_API void USC_CALL PluginAppendAllFrames(int source, int target);
USC_API void USC_CALL PluginAppendAllFramesName(const USC_Char* source, const USC_Char* target);
USC_API void USC_CALL PluginFillColor(int id, int frame, int color);
USC_API void USC_CALL PluginFillColorName(const USC_Char* name, int frame, int color);
USC_API void USC_CALL PluginFillColorAllFrames(int id, int color);
USC_API void USC_CALL PluginFillColorAllFramesName(const USC_Char* name, int color);

// Sequence edits retain durations and keyboard overrides, stop playback
// and reset the playhead. InsertDelay adds copies after the chosen frame.
// TrimStart drops a count. TrimEnd keeps its last frame index, inclusive.
USC_API void USC_CALL PluginDuplicateFirstFrame(int id, int count);
USC_API void USC_CALL PluginDuplicateFirstFrameName(const USC_Char* name, int count);
USC_API void USC_CALL PluginDuplicateFrames(int id);
USC_API void USC_CALL PluginDuplicateFramesName(const USC_Char* name);
USC_API void USC_CALL PluginDuplicateMirrorFrames(int id);
USC_API void USC_CALL PluginDuplicateMirrorFramesName(const USC_Char* name);
USC_API void USC_CALL PluginInsertDelay(int id, int frame, int delay);
USC_API void USC_CALL PluginInsertDelayName(const USC_Char* name, int frame, int delay);
USC_API void USC_CALL PluginReduceFrames(int id, int n);
USC_API void USC_CALL PluginReduceFramesName(const USC_Char* name, int n);
USC_API void USC_CALL PluginTrimStartFrames(int id, int count);
USC_API void USC_CALL PluginTrimStartFramesName(const USC_Char* name, int count);
USC_API void USC_CALL PluginTrimEndFrames(int id, int last);
USC_API void USC_CALL PluginTrimEndFramesName(const USC_Char* name, int last);
USC_API int USC_CALL PluginReverse(int id);
USC_API void USC_CALL PluginReverseAllFrames(int id);
USC_API void USC_CALL PluginReverseAllFramesName(const USC_Char* name);

// Mirrors flip the visual plane, keeping key overrides at their logical
// addresses. Fades include enabled overrides. The fade index is at full
// brightness. Neither operation changes the playhead.
USC_API int USC_CALL PluginMirrorHorizontally(int id);
USC_API int USC_CALL PluginMirrorVertically(int id);
USC_API void USC_CALL PluginFadeStartFrames(int id, int fade);
USC_API void USC_CALL PluginFadeStartFramesName(const USC_Char* name, int fade);
USC_API void USC_CALL PluginFadeEndFrames(int id, int fade);
USC_API void USC_CALL PluginFadeEndFramesName(const USC_Char* name, int fade);

// Named edits only address open animations, using the same bounds and
// color formats as the ID-based calls above. No edit reads or writes files.
USC_API int USC_CALL PluginUpdateFrameName(const USC_Char* name, int frame, float seconds,
                                          const int* colors, int count, const int* keys, int key_count);
USC_API int USC_CALL PluginGet1DColorName(const USC_Char* name, int frame, int led);
USC_API int USC_CALL PluginGet2DColorName(const USC_Char* name, int frame, int row, int column);
USC_API void USC_CALL PluginSet1DColorName(const USC_Char* name, int frame, int led, int color);
USC_API void USC_CALL PluginSet2DColorName(const USC_Char* name, int frame, int row, int column, int color);
USC_API int USC_CALL PluginGetKeyColorName(const USC_Char* name, int frame, int rzkey);
USC_API void USC_CALL PluginSetKeyColorName(const USC_Char* name, int frame, int rzkey, int color);
USC_API void USC_CALL PluginSetKeysColorName(const USC_Char* name, int frame,
                                            const int* rzkeys, int count, int color);
USC_API void USC_CALL PluginSetKeyColorAllFramesName(const USC_Char* name, int rzkey, int color);
USC_API void USC_CALL PluginSetKeysColorAllFramesName(const USC_Char* name,
                                                     const int* rzkeys, int count, int color);

// Layer two open animations with identical layouts. A frame index selects
// a target frame, cycling a shorter source. Offset variants place source
// frame i at target i + offset and skip out-of-range destinations.
// Edits keep the target's timing, playback state and idle selection.
// CopyAllKeys copies both planes. Masked operations combine the visual
// colors and any explicit source keys, keeping other target overrides.
USC_API void USC_CALL PluginCopyAllKeys(int source, int target, int frame);
USC_API void USC_CALL PluginCopyAllKeysName(const USC_Char* source, const USC_Char* target, int frame);

USC_API void USC_CALL PluginCopyNonZeroAllKeys(int source, int target, int frame);
USC_API void USC_CALL PluginCopyNonZeroAllKeysName(
    const USC_Char* source, const USC_Char* target, int frame);
USC_API void USC_CALL PluginCopyNonZeroAllKeysOffset(int source, int target, int frame, int offset);
USC_API void USC_CALL PluginCopyNonZeroAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset);
USC_API void USC_CALL PluginCopyNonZeroAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginCopyNonZeroAllKeysAllFramesName(const USC_Char* source, const USC_Char* target);
USC_API void USC_CALL PluginCopyNonZeroAllKeysAllFramesOffset(int source, int target, int offset);
USC_API void USC_CALL PluginCopyNonZeroAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset);

USC_API void USC_CALL PluginCopyZeroAllKeys(int source, int target, int frame);
USC_API void USC_CALL PluginCopyZeroAllKeysName(const USC_Char* source, const USC_Char* target, int frame);
USC_API void USC_CALL PluginCopyZeroAllKeysOffset(int source, int target, int frame, int offset);
USC_API void USC_CALL PluginCopyZeroAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset);
USC_API void USC_CALL PluginCopyZeroAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginCopyZeroAllKeysAllFramesName(const USC_Char* source, const USC_Char* target);
USC_API void USC_CALL PluginCopyZeroAllKeysAllFramesOffset(int source, int target, int offset);
USC_API void USC_CALL PluginCopyZeroAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset);

// NonZeroTarget copies only where both colors are nonblack. ZeroTarget
// and NonZeroTargetZero copy nonblack colors into black destinations.
USC_API void USC_CALL PluginCopyNonZeroTargetAllKeys(int source, int target, int frame);
USC_API void USC_CALL PluginCopyNonZeroTargetAllKeysName(
    const USC_Char* source, const USC_Char* target, int frame);
USC_API void USC_CALL PluginCopyNonZeroTargetAllKeysOffset(int source, int target, int frame, int offset);
USC_API void USC_CALL PluginCopyNonZeroTargetAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset);
USC_API void USC_CALL PluginCopyNonZeroTargetAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesName(
    const USC_Char* source, const USC_Char* target);
USC_API void USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesOffset(int source, int target, int offset);
USC_API void USC_CALL PluginCopyNonZeroTargetAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset);

USC_API void USC_CALL PluginCopyZeroTargetAllKeys(int source, int target, int frame);
USC_API void USC_CALL PluginCopyZeroTargetAllKeysName(
    const USC_Char* source, const USC_Char* target, int frame);
USC_API void USC_CALL PluginCopyZeroTargetAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginCopyZeroTargetAllKeysAllFramesName(
    const USC_Char* source, const USC_Char* target);

USC_API void USC_CALL PluginCopyNonZeroTargetZeroAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginCopyNonZeroTargetZeroAllKeysAllFramesName(
    const USC_Char* source, const USC_Char* target);

// Add and subtract saturate each channel. Target variants also require
// a nonblack destination.
USC_API void USC_CALL PluginAddNonZeroAllKeys(int source, int target, int frame);
USC_API void USC_CALL PluginAddNonZeroAllKeysName(
    const USC_Char* source, const USC_Char* target, int frame);
USC_API void USC_CALL PluginAddNonZeroAllKeysOffset(int source, int target, int frame, int offset);
USC_API void USC_CALL PluginAddNonZeroAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset);
USC_API void USC_CALL PluginAddNonZeroAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginAddNonZeroAllKeysAllFramesName(const USC_Char* source, const USC_Char* target);
USC_API void USC_CALL PluginAddNonZeroAllKeysAllFramesOffset(int source, int target, int offset);
USC_API void USC_CALL PluginAddNonZeroAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset);

USC_API void USC_CALL PluginAddNonZeroTargetAllKeysOffset(int source, int target, int frame, int offset);
USC_API void USC_CALL PluginAddNonZeroTargetAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset);
USC_API void USC_CALL PluginAddNonZeroTargetAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginAddNonZeroTargetAllKeysAllFramesName(
    const USC_Char* source, const USC_Char* target);
USC_API void USC_CALL PluginAddNonZeroTargetAllKeysAllFramesOffset(int source, int target, int offset);
USC_API void USC_CALL PluginAddNonZeroTargetAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset);

USC_API void USC_CALL PluginSubtractNonZeroAllKeys(int source, int target, int frame);
USC_API void USC_CALL PluginSubtractNonZeroAllKeysName(
    const USC_Char* source, const USC_Char* target, int frame);
USC_API void USC_CALL PluginSubtractNonZeroAllKeysOffset(int source, int target, int frame, int offset);
USC_API void USC_CALL PluginSubtractNonZeroAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset);
USC_API void USC_CALL PluginSubtractNonZeroAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginSubtractNonZeroAllKeysAllFramesName(
    const USC_Char* source, const USC_Char* target);
USC_API void USC_CALL PluginSubtractNonZeroAllKeysAllFramesOffset(int source, int target, int offset);
USC_API void USC_CALL PluginSubtractNonZeroAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset);

USC_API void USC_CALL PluginSubtractNonZeroTargetAllKeysOffset(
    int source, int target, int frame, int offset);
USC_API void USC_CALL PluginSubtractNonZeroTargetAllKeysOffsetName(
    const USC_Char* source, const USC_Char* target, int frame, int offset);
USC_API void USC_CALL PluginSubtractNonZeroTargetAllKeysAllFrames(int source, int target);
USC_API void USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesName(
    const USC_Char* source, const USC_Char* target);
USC_API void USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesOffset(int source, int target, int offset);
USC_API void USC_CALL PluginSubtractNonZeroTargetAllKeysAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int offset);

// Selected keys copy the effective source color into an explicit keyboard
// override. All RZKEY coordinates must be valid before any key is changed.
USC_API void USC_CALL PluginCopyKeyColor(int source, int target, int frame, int rzkey);
USC_API void USC_CALL PluginCopyKeyColorName(
    const USC_Char* source, const USC_Char* target, int frame, int rzkey);
USC_API void USC_CALL PluginCopyKeyColorOffset(int source, int target, int frame, int rzkey, int offset);
USC_API void USC_CALL PluginCopyKeyColorAllFrames(int source, int target, int rzkey);
USC_API void USC_CALL PluginCopyKeyColorAllFramesName(
    const USC_Char* source, const USC_Char* target, int rzkey);
USC_API void USC_CALL PluginCopyKeyColorAllFramesOffset(int source, int target, int rzkey, int offset);
USC_API void USC_CALL PluginCopyKeyColorAllFramesOffsetName(
    const USC_Char* source, const USC_Char* target, int rzkey, int offset);

USC_API void USC_CALL PluginCopyNonZeroKeyColor(int source, int target, int frame, int rzkey);
USC_API void USC_CALL PluginCopyNonZeroKeyColorName(
    const USC_Char* source, const USC_Char* target, int frame, int rzkey);

USC_API void USC_CALL PluginCopyZeroKeyColor(int source, int target, int frame, int rzkey);
USC_API void USC_CALL PluginCopyZeroKeyColorName(
    const USC_Char* source, const USC_Char* target, int frame, int rzkey);

// CopyKeysColorOffset uses absolute source and target frame indices.
USC_API void USC_CALL PluginCopyKeysColor(int source, int target, int frame, const int* keys, int count);
USC_API void USC_CALL PluginCopyKeysColorName(
    const USC_Char* source, const USC_Char* target, int frame, const int* keys, int count);
USC_API void USC_CALL PluginCopyKeysColorOffset(
    int source, int target, int source_frame, int target_frame,
    const int* keys, int count);
USC_API void USC_CALL PluginCopyKeysColorOffsetName(
    const USC_Char* source, const USC_Char* target, int source_frame, int target_frame,
    const int* keys, int count);
USC_API void USC_CALL PluginCopyKeysColorAllFrames(int source, int target, const int* keys, int count);
USC_API void USC_CALL PluginCopyKeysColorAllFramesName(
    const USC_Char* source, const USC_Char* target, const int* keys, int count);

#ifdef __cplusplus
}
#endif
