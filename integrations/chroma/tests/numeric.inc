void numeric(Api& api) {
    CHECK(api.PluginIsInitializedD() == 0);
    CHECK(api.PluginGetRGBD(1, 2, 3) == 0x030201);
    CHECK(api.PluginInitD() == 0);
    CHECK(api.PluginIsInitializedD() == 1);

    constexpr auto name = USC_TEXT("Numeric");
    const auto bytes = clip_bytes(1, 3, 192);
    const double id = api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), name);
    CHECK(id >= 0 && api.PluginGetAnimationD(name) == id);
    CHECK(api.PluginGetDeviceTypeNameD(name) == static_cast<double>(USC_2D) && api.PluginGetDeviceNameD(name) == 3);
    CHECK(api.PluginGetMaxRowD(3) == 8 && api.PluginGetMaxColumnD(3) == 24);
    CHECK(api.PluginMakeBlankFramesNameD(name, 3, 0.01, 0) == 0);
    CHECK(api.PluginGetFrameCountNameD(name) == 3);
    CHECK(api.PluginSetKeyColorRGBNameD(name, 2, 0x0203, 6, 7, 8) == 0);
    CHECK(api.PluginSet2DColorNameD(name, 2, 3 * 24 + 4, 77) == 0);
    CHECK(api.PluginSet2DColorNameD(name, 2, 191, 0x030201) == 0);
    CHECK(api.PluginGetKeyColorD(name, 2, 0x0203) == 0x080706);
    CHECK(api.PluginGet2DColorNameD(name, 2, 3, 4) == 77);
    CHECK(api.PluginGet2DColorNameD(name, 2, 7, 23) == 0x030201);

    for (const double bad : {0.5, -0.5, 2147483648., -2147483649.,
                             std::numeric_limits<double>::infinity(),
                             std::numeric_limits<double>::quiet_NaN(),
                             (std::numeric_limits<double>::max)()}) {
        CHECK(api.PluginSet2DColorNameD(name, 2, bad, 1) == -1);
        CHECK(api.PluginSet2DColorNameD(name, 2, 191, bad) == -1);
        CHECK(api.PluginSetKeyColorNameD(name, 2, bad, 5) == -1);
        CHECK(api.PluginGetRGBD(1, bad, 3) == -1);
        CHECK(api.PluginPlayAnimationNameD(name, bad) == -1);
        CHECK(api.PluginCloseAnimationD(bad) == -1);
    }
    CHECK(api.PluginSet2DColorNameD(name, 3, 0, 0) == -1);
    CHECK(api.PluginSet2DColorNameD(name, 2, 192, 0) == -1);
    CHECK(api.PluginSet2DColorNameD(nullptr, 0, 0, 0) == -1);
    CHECK(api.PluginSetChromaCustomFlagNameD(name, 2) == -1);
    CHECK(api.PluginPlayAnimationNameD(name, -1) == -1);
    CHECK(api.PluginIsPlayingNameD(name) == 0);
    CHECK(api.PluginGetCurrentFrameNameD(name) == 0);
    CHECK(api.PluginGetFrameCountNameD(name) == 3);
    CHECK(api.PluginPreviewFrameD(id, 2) == id);

    // Duration is a float in the typed API. One older threshold adapter
    // uses actual int parameters even though it has the D suffix.
    CHECK(api.PluginOverrideFrameDurationD(id, 1e99) == -1);
    CHECK(api.PluginOverrideFrameDurationD(id, 1e-99) == -1);
    CHECK(api.PluginOverrideFrameDurationD(id, 0.25) == id);
    CHECK(api.PluginSubtractThresholdColorsMinMaxRGBNameD(name, 2, 7, 1, 2, 3, 99, 4, 5, 6) == 0);
    CHECK(api.PluginGet2DColorNameD(name, 2, 7, 23) == 0);
    CHECK(api.PluginDuplicateFramesNameD(name) == 0);
    CHECK(api.PluginGetFrameCountNameD(name) == 6);
    CHECK(api.PluginTrimEndFramesNameD(name, 2) == 0);
    CHECK(api.PluginGetFrameCountNameD(name) == 3);
    CHECK(api.PluginCloseAnimationD(id) == id);
    CHECK(api.PluginGetAnimationD(name) == -1);
    CHECK(api.PluginUninitD() == 0);
    CHECK(api.PluginIsInitializedD() == 0);
}
