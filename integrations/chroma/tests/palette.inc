// Check public entry points through the DLL and observe both planes on
// the wire. A cached preview must never conceal a subsequent edit.
void palette(Api& api) {
    CHECK(api.PluginAddColor(0x00ff01, 0x0404ff) == 0x04ffff);
    CHECK(api.PluginSubtractColor(0x0100ff, 0x020401) == 0xfe);
    CHECK(api.PluginAddColor(-1, 0) == -1);
    CHECK(api.PluginLerp(-5.f, 5.f, 0.25f) == -2.5f);
    CHECK(api.PluginLerpColor(0x00ffff, 0xff0000, 0.5f) == 0x7f7f7f);
    CHECK(api.PluginLerpColor(0, 0xffffff, -1) == -1);
    int keymap[132]{};
    keymap[131] = 0x02000000;
    EXPECT(api.PluginSetCustomColorFlag2D(USC_2D_KEYBOARD, keymap), USC_INVALID_PARAMETER);
    CHECK(keymap[0] == 0);
    keymap[131] = 255;
    OK(api.PluginSetCustomColorFlag2D(USC_2D_KEYBOARD, keymap));
    CHECK(keymap[0] == 0x01000000 && keymap[131] == 0x010000ff);
    EXPECT(api.PluginSetCustomColorFlag2D(USC_2D_MOUSE, keymap), USC_INVALID_PARAMETER);

    OK(api.Init());
    constexpr auto name = USC_TEXT("Colors");
    const auto bytes = clip_bytes(0, 0, 5);
    const int id = api.USC_OpenAnimationBytes(bytes.data(), bytes.size(), name);
    CHECK(id >= 0);
    api.PluginMakeBlankFramesRGBName(name, 2, 1.f, 0, 0, 0);
    api.PluginSet1DColor(id, 0, 0, 0xffffff);
    api.PluginLoadAnimation(id);
    api.PluginFillNonZeroColorAllFramesRGB(id, 4, 0x35, 6);
    api.PluginFillNonZeroColorAllFramesRGBName(name, 256, 1, 2);
    CHECK(api.PluginPreviewFrame(id, 0) == id);
    CHECK(api.PluginGet1DColorName(name, 1, 0) == 0);
    api.PluginFillZeroColorRGBName(name, 0, 10, 20, 30);
    CHECK(api.PluginGet1DColor(id, 0, 1) == 0x1e140a);
    api.PluginOffsetNonZeroColorsAllFrames(id, -10, -40, 300);
    CHECK(api.PluginGet1DColor(id, 0, 1) == 0xff0000);
    CHECK(api.PluginGet1DColor(id, 1, 1) == 0);
    api.PluginOffsetColorsName(name, 0, INT_MAX, INT_MIN, INT_MIN);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 255);
    api.PluginFillColorAllFramesRGBName(name, 200, 50, 100);
    api.PluginCopyBlueChannelAllFramesName(name, 0.5f, 1.f);
    CHECK(api.PluginGet1DColor(id, 1, 1) == 0x646432);
    api.PluginMultiplyIntensityName(name, 1, 2.f);
    api.PluginMultiplyIntensity(id, 1, std::numeric_limits<float>::infinity());
    CHECK(api.PluginGet1DColor(id, 1, 1) == 0xc8c864);
    api.PluginMultiplyIntensityRGB(id, 1, 255, 0, 255);
    CHECK(api.PluginGet1DColor(id, 1, 1) == 0xc80064);
    api.PluginFillThresholdRGBColorsRGBName(name, 0, 60, 110, 99, 1, 2, 3);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 0x646432);
    api.PluginFillThresholdColorsName(name, 0, 110, 0x090909);
    api.PluginFillColorRGB(id, 1, 201, 202, 203);
    api.PluginSubtractThresholdColorsMinMaxAllFramesRGB(id, 10, 9, 20, 4, 200, 1, 2, 3);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 0x050000);
    CHECK(api.PluginGet1DColor(id, 1, 0) == 0xc8c8c8);
    api.PluginFillThresholdColorsMinMaxAllFramesRGBName(name, 10, 1, 2, 3, 150, 8, 9, 10);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 0x030201);
    CHECK(api.PluginGet1DColor(id, 1, 0) == 0x0a0908);
    api.PluginInvertColorsAllFramesName(name);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 0xfcfdfe);
    api.PluginFillColorAllFramesRGB(id, 255, 255, 255);
    api.PluginMultiplyColorLerpAllFramesName(name, 0, 0xffffff);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 0x7f7f7f && api.PluginGet1DColor(id, 1, 0) == 0xffffff);
    api.PluginFillColor(id, 0, 0);
    api.PluginMultiplyNonZeroTargetColorLerpAllFrames(id, 0xffffff, 0x030201);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 0 && api.PluginGet1DColor(id, 1, 0) == 0x030201);
    api.PluginMultiplyTargetColorLerpName(name, 0, 23, 60);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 23);
    api.PluginMakeBlankFramesRandom(id, 100000, 1.f);
    CHECK(api.PluginGetFrameCount(id) == 2);
    api.PluginMakeBlankFramesRandomBlackAndWhiteName(name, 4, 1.f);
    CHECK(api.PluginGetFrameCount(id) == 4);
    for (int f = 0; f < 4; ++f) {
        const int c = api.PluginGet1DColor(id, f, 0);
        CHECK(c == (c & 255) * 0x010101 && api.PluginGet1DColor(id, f, 4) == c);
    }
    api.PluginFillRandomColorsAllFrames(id);
    api.PluginFillRandomColorsBlackAndWhiteName(name, 2);
    for (int pixel = 0; pixel < 5; ++pixel) {
        const int c = api.PluginGet1DColor(id, 2, pixel);
        CHECK(c == (c & 255) * 0x010101);
    }

    const auto ext = clip_bytes(1, 3, 192);
    constexpr auto board = USC_TEXT("Keyboard");
    const int kb = api.USC_OpenAnimationBytes(ext.data(), ext.size(), board);
    CHECK(kb > id);
    api.PluginFillColorAllFramesRGBName(board, 1, 2, 3);
    api.PluginSetKeyRowColumnColorName(board, 0, 2, 3, 0);
    api.PluginSetKeyRowColumnColorName(board, 0, INT_MIN, INT_MAX, 1);
    api.PluginSetKeyNonZeroColorRGB(kb, 0, 0x0203, 5, 6, 7);
    api.PluginSetKeyZeroColorRGBName(board, 0, 0, 5, 6, 7);
    CHECK(api.PluginGetKeyColor(kb, 0, 0x0203) == 0);
    CHECK(api.PluginGetKeyColor(kb, 0, 0) == 0x030201);
    const int group[] = {0, 0x0203, 0xffff};
    api.PluginSetKeysNonZeroColorAllFramesName(board, group, 2, 3);
    api.PluginSetKeysZeroColorAllFramesRGB(kb, group, 3, 0, 1, 2);
    CHECK(api.PluginGetKeyColor(kb, 1, 0x0203) == 3);
    CHECK(api.PluginPreviewFrame(kb, 0) == kb);
    api.PluginSetChromaCustomFlagName(board, false);
    CHECK(api.PluginPreviewFrame(kb, 0) == kb);
    api.PluginSetChromaCustomColorAllFrames(kb);
    api.PluginSet2DColor(kb, 0, 3, 4, 0x010101);
    CHECK(api.PluginGetKeyColor(kb, 0, 0x0203) == 0);
    CHECK(api.PluginGet2DColor(kb, 0, 0, 0) == 0x030201);
    OK(api.UnInit());
}
