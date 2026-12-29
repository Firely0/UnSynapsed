void device_state(Api& api) {
    const auto prepared = api.entry<int(USC_CALL*)(int)>("GetTestPreparedFrames");
    CHECK(api.PluginSetDevice(1, USC_1D, USC_1D_LINK) == -1 && prepared(1) == -1);
    api.PluginUsePreloading(1, false);
    constexpr auto name = USC_TEXT("雪 🎨_ChromaLink.chroma");
    USC_AppInfo app{USC_TEXT("Device state"), {}, {},
                    USC_SUPPORT_KEYBOARD | USC_SUPPORT_LINK | USC_SUPPORT_HEADSET, USC_GAME};
    OK(api.PluginInitSDK(&app));
    OK(api.PluginGetLibraryLoadedState());
    CHECK(api.PluginGetLibraryLoadedStateD() == 0.0);
    api.PluginUsePreloadingName(nullptr, false);
    api.PluginUsePreloadingName(USC_TEXT("unused.chroma"), false);
    CHECK(api.PluginGetAnimationCount() == 0); // No automatic file open.

    const auto data = clip_bytes(0, 0, 5, 3);
    const int id = api.USC_OpenAnimationBytes(data.data(), data.size(), name);
    CHECK(id >= 0 && prepared(id) == 0);
    api.PluginPlayAnimationFrame(id, 3, true);
    CHECK(prepared(id) == 0 && !api.PluginIsPlaying(id));
    api.PluginPlayAnimationFrame(id, 1, true);
    CHECK(prepared(id) == 3 && api.PluginIsPlayingType(USC_1D, USC_1D_LINK));
    CHECK(api.PluginSetDevice(id, USC_1D, USC_1D_LINK) == id);
    CHECK(api.PluginSetDevice(id, USC_2D, USC_2D_MOUSE) == -1); // Not registered.
    CHECK(api.PluginSetDevice(id, -1, 0) == -1);
    CHECK(api.PluginSetDevice(id, USC_1D, INT_MAX) == -1);
    CHECK(api.PluginSetDevice(-1, USC_1D, USC_1D_HEADSET) == -1);
    api.PluginUsePreloading(id, false);
    CHECK(prepared(id) == 3 && api.PluginHasAnimationLoop(id));
    CHECK(api.PluginIsPlaying(id) && api.PluginGetCurrentFrame(id) == 1);
    CHECK(api.PluginGet1DColor(id, 1, 0) == 6 && api.PluginGetFrameCount(id) == 3);

    // The flag affects automatic preparation. It neither unloads existing
    // caches nor interferes with edits or explicit loading.
    api.PluginUnloadAnimationName(name);
    CHECK(prepared(id) == 0);
    api.PluginPlayAnimationFrame(id, 2, true);
    CHECK(prepared(id) == 1);
    api.PluginSet1DColor(id, 2, 0, 42);
    CHECK(prepared(id) == 0);
    api.PluginUsePreloadingName(name, true);
    CHECK(prepared(id) == 0 && api.PluginGetCurrentFrame(id) == 2);
    api.PluginPlayAnimationFrame(id, 2, true);
    CHECK(prepared(id) == 3);
    CHECK(api.PluginUnloadAnimation(id) == id);
    api.PluginUsePreloadingName(name, false);
    api.PluginSetIdleAnimation(id);
    CHECK(prepared(id) == 0);
    api.PluginPlayComposite(USC_TEXT("雪 🎨"), true);
    CHECK(prepared(id) == 1 && api.PluginIsPlaying(id));
    CHECK(api.PluginLoadAnimation(id) == id && prepared(id) == 3);
    api.PluginPauseAnimation(id);
    CHECK(api.PluginIsAnimationPaused(id));

    // Identical dimensions still belong to different devices. Retargeting
    // must not stop a different clip already playing on the new class.
    const int other = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_HEADSET);
    CHECK(other > id);
    api.PluginMakeBlankFrames(other, 1, 60.f, 55);
    CHECK(api.PluginPlayAnimation(other) == other);
    CHECK(api.PluginSetDevice(id, USC_1D, USC_1D_HEADSET) == id);
    CHECK(api.PluginGetAnimation(name) == id && api.PluginGetAnimationId(0) == id);
    CHECK(api.PluginGetDeviceName(name) == USC_1D_HEADSET && api.PluginGetFrameCount(id) == 1);
    CHECK(api.PluginGetFrameDuration(id, 0) == 0.1f && api.PluginGet1DColor(id, 0, 4) == 0);
    CHECK(!api.PluginIsAnimationPaused(id) && !api.PluginHasAnimationLoop(id));
    CHECK(prepared(id) == 0 && api.PluginGetCurrentFrame(id) == 0);
    api.PluginResumeAnimation(id, true);
    CHECK(!api.PluginIsPlaying(id) && api.PluginIsPlaying(other));
    CHECK(api.PluginStopAnimation(other) == other);
    api.PluginUseIdleAnimations(true); // The old idle binding must be gone.
    api.PluginMakeBlankFrames(id, 3, 60.f, 12);
    api.PluginPlayAnimationFrame(id, 2, false);
    CHECK(prepared(id) == 1); // Same clip, same preloading preference.

    CHECK(api.PluginSetDevice(id, USC_2D, USC_2D_KEYBOARD) == id);
    CHECK(!api.PluginIsPlaying(id) && api.PluginGetCurrentFrame(id) == 0);
    CHECK(api.PluginGetDeviceTypeName(name) == USC_2D && api.PluginGet1DColor(id, 0, 0) == -1);
    api.PluginSetKeyColor(id, 0, 0x0203, 99);
    api.PluginSet2DColor(id, 0, 0, 0, 87);
    CHECK(api.PluginLoadAnimation(id) == id && prepared(id) == 1);
    CHECK(api.PluginSetDevice(id, USC_2D, USC_2D_KEYBOARD_EXTENDED) == id);
    CHECK(prepared(id) == 0 && api.PluginGetKeyColor(id, 0, 0x0203) == 0);
    CHECK(api.PluginGet2DColor(id, 0, 7, 23) == 0);
    CHECK(api.PluginPreviewFrame(id, 0) == id); // Exact blank planes checked on the wire.

    // At the 2,048-frame session limit a device change can still release
    // space. Loading an idle clip in advance need not paint anything.
    api.PluginMakeBlankFrames(id, 1024, 1.f, 3);
    api.PluginMakeBlankFrames(other, 1024, 1.f, 4);
    api.PluginUsePreloading(id, true);
    api.PluginSetIdleAnimation(id);
    CHECK(prepared(id) == 1024 && prepared(other) == 0);
    CHECK(api.PluginSetDevice(id, USC_1D, USC_1D_LINK) == id);
    CHECK(prepared(id) == 0 && api.PluginGetFrameCount(id) == 1);
    CHECK(api.PluginGetFrameCount(other) == 1024);

    // Exercise the shared gate while changing formats and caching the
    // resulting single frame. Every successful edit keeps the same ID.
    const auto change = [&](int type, int device) {
        for (int i = 0; i < 16; ++i) {
            CHECK(api.PluginSetDevice(id, type, device) == id);
            CHECK(api.PluginLoadAnimation(id) == id);
        }
    };
    std::thread thread(change, USC_1D, USC_1D_HEADSET);
    change(USC_2D, USC_2D_KEYBOARD);
    thread.join();
    CHECK(api.PluginGetAnimation(name) == id && prepared(id) == 1);
    CHECK(api.PluginSetDevice(id, USC_1D, USC_1D_LINK) == id);
    CHECK(api.PluginPreviewFrame(id, 0) == id);
    CHECK(api.PluginCloseAnimation(id) == id && prepared(id) == -1);
    const int fresh = api.USC_OpenAnimationBytes(data.data(), data.size(), name);
    CHECK(fresh > other && api.PluginSetDevice(id, USC_1D, USC_1D_HEADSET) == -1);
    api.PluginUsePreloading(id, false);
    api.PluginUseIdleAnimations(false);
    api.PluginSetIdleAnimation(fresh);
    CHECK(prepared(fresh) == 3 && api.PluginGetDevice(fresh) == USC_1D_LINK);
    OK(api.UnInit());
    EXPECT(api.PluginGetLibraryLoadedState(), USC_NOT_VALID_STATE);
    CHECK(api.PluginGetLibraryLoadedStateD() == static_cast<double>(USC_NOT_VALID_STATE));
}
