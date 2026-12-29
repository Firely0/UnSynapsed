// Loaded through the public symbol table. Only the play and preview calls
// below should reach the private HTTP fixture.
void timeline_sequence(Api& api) {
    constexpr auto name = USC_TEXT("Time 🎨");
    const auto data = clip_bytes(0, 0, 5, 3);
    const int id = api.USC_OpenAnimationBytes(data.data(), data.size(), name);
    CHECK(id >= 0);
    const int middle[]{6, 7, 8, 9, 10};
    CHECK(api.PluginUpdateFrame(id, 1, 120.f, middle, 5, nullptr, 0) == id);
    const auto expect = [&](std::initializer_list<int> starts) {
        CHECK(api.PluginGetFrameCountName(name) == static_cast<int>(starts.size()));
        int frame = 0;
        for (int first : starts) {
            float seconds = 0;
            int colors[5]{};
            CHECK(api.PluginGetFrame(id, frame++, &seconds, colors, 5, nullptr, 0) == id);
            CHECK(seconds == (first == 6 ? 120.f : 60.f));
            for (int led = 0; led < 5; ++led) CHECK(colors[led] == first + led);
        }
    };
    api.PluginSetIdleAnimation(id);
    api.PluginPlayAnimationFrame(id, 1, true);
    constexpr int huge = std::numeric_limits<int>::max();
    api.PluginDuplicateFirstFrame(id, huge);
    api.PluginDuplicateFirstFrameName(name, 0);
    api.PluginDuplicateFramesName(nullptr);
    api.PluginDuplicateMirrorFramesName(USC_TEXT("Missing"));
    api.PluginInsertDelay(id, 1, huge);
    api.PluginInsertDelay(id, -1, 2);
    api.PluginInsertDelayName(name, 3, 2);
    api.PluginInsertDelayName(name, 1, -1);
    api.PluginReduceFrames(id, 1);
    api.PluginReduceFramesName(name, huge);
    api.PluginTrimEndFrames(id, huge);
    api.PluginTrimEndFramesName(name, -1);
    api.PluginTrimStartFramesName(name, 3);
    api.PluginTrimStartFrames(id, -1);
    api.PluginFadeEndFramesName(name, -1);
    api.PluginFadeStartFrames(id, huge);
    api.PluginFadeEndFrames(id, 2); // No ramp after the last frame.
    api.PluginFadeStartFramesName(name, 0);
    CHECK(api.PluginIsPlaying(id) && api.PluginGetCurrentFrame(id) == 1);
    expect({1, 6, 11});
    api.PluginDuplicateFramesName(name);
    CHECK(!api.PluginIsPlaying(id) && api.PluginGetCurrentFrame(id) == 0);
    api.PluginUseIdleAnimation(USC_IDLE_LINK, true); // Binding removed by the edit.
    expect({1, 1, 6, 6, 11, 11});
    api.PluginReduceFrames(id, 2);
    expect({1, 6, 11});
    api.PluginDuplicateFrames(id);
    api.PluginReduceFramesName(name, 3);
    expect({1, 1, 6, 11});
    api.PluginTrimStartFramesName(name, 1);
    api.PluginDuplicateMirrorFrames(id);
    expect({1, 6, 11, 11, 6, 1});
    api.PluginTrimEndFramesName(name, 2);
    expect({1, 6, 11});
    api.PluginDuplicateMirrorFramesName(name);
    api.PluginTrimStartFrames(id, 3);
    expect({11, 6, 1});
    CHECK(api.PluginReverse(id) == id);
    expect({1, 6, 11});
    api.PluginReverseAllFramesName(name);
    expect({11, 6, 1});
    api.PluginReverseAllFrames(id);
    // Two callers each submit an odd number of reversals. Interleaving
    // cannot lose an edit or expose a partly reordered sequence.
    const auto turn = [&] {
        for (int i = 0; i < 31; ++i) {
            api.PluginReverseAllFramesName(name);
            const int first = api.PluginGet1DColor(id, 0, 0);
            CHECK(first == 1 || first == 11);
        }
    };
    std::thread other(turn);
    turn();
    other.join();
    expect({1, 6, 11});
    api.PluginInsertDelay(id, 1, 2);
    expect({1, 6, 6, 6, 11});
    api.PluginReduceFramesName(name, 3);
    expect({1, 6, 6, 11}); // A partial final group is retained.
    api.PluginTrimEndFrames(id, 1);
    api.PluginInsertDelayName(name, 1, 1);
    expect({1, 6, 6});
    api.PluginDuplicateFirstFrame(id, 4);
    expect({1, 1, 1, 1});
    api.PluginDuplicateFirstFrameName(name, 2);
    expect({1, 1});
    CHECK(api.PluginLoadAnimation(id) == id);
    CHECK(api.PluginMirrorHorizontally(id) == id && api.PluginMirrorVertically(id) == id);
    CHECK(api.PluginGet1DColor(id, 0, 0) == 5);
    CHECK(api.PluginPreviewFrame(id, 1) == id);

    api.PluginMakeBlankFrames(id, 5, 60.f, 0x03fffe);
    api.PluginFadeStartFrames(id, 2);
    api.PluginFadeEndFramesName(name, 2);
    for (int i = 0; i < 5; ++i) {
        constexpr int expected[]{0, 0x02807f, 0x03fffe, 0x02807f, 0};
        CHECK(api.PluginGet1DColor(id, i, 4) == expected[i]);
    }
    CHECK(api.PluginGetTotalDuration(id) == 300.f);
    CHECK(api.PluginCloseAnimation(id) == id && api.PluginReverse(id) == -1);
}

void timeline_grid(Api& api) {
    constexpr auto name = USC_TEXT("Grid");
    const auto data = clip_bytes(1, 3, 192, 5);
    const int id = api.USC_OpenAnimationBytes(data.data(), data.size(), name);
    CHECK(id >= 0);
    int colors[192]{}, keys[132]{};
    colors[191] = 0xf10501;
    keys[47] = std::bit_cast<int>(0xff010305u);
    keys[48] = 0x00334455; // Disabled entry.
    keys[49] = 0x01000000; // Enabled black.
    for (int i = 0; i < 5; ++i) {
        colors[0] = 0x01457f + i;
        keys[0] = 0x01555555 + i;
        CHECK(api.PluginUpdateFrame(id, i, static_cast<float>(60 + i), colors, 192, keys, 132) == id);
    }
    api.PluginPlayAnimationFrame(id, 2, true);
    api.PluginPauseAnimation(id);
    CHECK(api.PluginLoadAnimation(id) == id);
    CHECK(api.PluginMirrorHorizontally(id) == id);
    CHECK(api.PluginGet2DColor(id, 0, 0, 23) == 0x01457f);
    CHECK(api.PluginGet2DColor(id, 3, 7, 0) == 0xf10501);
    CHECK(api.PluginMirrorVertically(id) == id);
    CHECK(api.PluginGet2DColor(id, 3, 7, 23) == 0x014582);
    CHECK(api.PluginGet2DColor(id, 0, 0, 0) == 0xf10501);
    CHECK(api.PluginGetKeyColor(id, 2, 0x0203) == 0x010305);
    api.PluginFadeStartFramesName(name, 2);
    api.PluginFadeEndFrames(id, 2);
    CHECK(api.PluginIsAnimationPaused(id) && api.PluginGetCurrentFrame(id) == 2);
    CHECK(api.PluginGet2DColor(id, 2, 0, 0) == 0xf10501);
    CHECK(api.PluginGetKeyColor(id, 1, 0x0203) == 0x010203);
    CHECK(api.PluginGetKeyColor(id, 4, 0x0203) == 0);
    CHECK(api.PluginPreviewFrame(id, 1) == id);
    CHECK(api.PluginPreviewFrame(id, 4) == id);
    CHECK(api.PluginReverse(id) == id);
    CHECK(api.PluginGetCurrentFrame(id) == 0 && api.PluginGetFrameDuration(id, 0) == 64.f);
    CHECK(api.PluginGetKeyColor(id, 1, 0) == 0x2b2b2c);
    api.PluginDuplicateMirrorFramesName(name);
    float seconds = 0;
    CHECK(api.PluginGetFrame(id, 8, &seconds, colors, 192, keys, 132) == id);
    CHECK(seconds == 63.f && colors[191] == 0x012341);
    CHECK(keys[47] == std::bit_cast<int>(0xff010203u) && keys[48] == 0x00334455 && keys[49] == 0x01000000);
    CHECK(api.PluginCloseAnimation(id) == id);
}

void timeline_layouts(Api& api) {
    // In particular the mouse has an odd number of rows and columns.
    // An independent row-major pattern identifies every source pixel.
    struct Shape { uint8_t type, device; int rows, columns; };
    for (auto shape : {Shape{0, 0, 1, 5}, {0, 1, 1, 5}, {0, 2, 1, 15},
                       {1, 0, 6, 22}, {1, 1, 4, 5}, {1, 2, 9, 7}, {1, 3, 8, 24}}) {
        const int rows = shape.rows, cols = shape.columns;
        const int count = rows * cols;
        const auto data = clip_bytes(shape.type, shape.device, static_cast<uint32_t>(count));
        const int id = api.USC_OpenAnimationBytes(data.data(), data.size(), nullptr);
        CHECK(id >= 0);
        const auto verify = [&](bool horizontal, bool vertical) {
            for (int frame = 0; frame < 2; ++frame) {
                float seconds = 0;
                int colors[192]{};
                CHECK(api.PluginGetFrame(id, frame, &seconds, colors, count, nullptr, 0) == id);
                CHECK(seconds == 60.f);
                for (int i = 0; i < count; ++i) {
                    const int row = vertical ? rows - 1 - i / cols : i / cols;
                    const int col = horizontal ? cols - 1 - i % cols : i % cols;
                    CHECK(colors[i] == frame * count + row * cols + col + 1);
                }
            }
        };
        CHECK(api.PluginMirrorHorizontally(id) == id);
        verify(true, false);
        CHECK(api.PluginMirrorVertically(id) == id);
        verify(true, true);
        CHECK(api.PluginMirrorHorizontally(id) == id);
        verify(false, true);
        CHECK(api.PluginMirrorVertically(id) == id);
        verify(false, false);
        CHECK(api.PluginCloseAnimation(id) == id);
    }
}

void timeline_limits(Api& api) {
    const auto data = clip_bytes(0, 0, 5, 512, 1.f);
    constexpr auto name = USC_TEXT("Bounded");
    const int id = api.USC_OpenAnimationBytes(data.data(), data.size(), name);
    CHECK(id >= 0);
    api.PluginDuplicateFrames(id);
    CHECK(api.PluginGetFrameCount(id) == 1024 && api.PluginGet1DColor(id, 1023, 4) == 2560);
    api.PluginDuplicateMirrorFramesName(name);
    api.PluginInsertDelayName(name, 0, 1);
    CHECK(api.PluginGetFrameCount(id) == 1024 && api.PluginGet1DColor(id, 1023, 4) == 2560);
    const int other = api.PluginCopyAnimation(id, USC_TEXT("Other"));
    CHECK(other > id);
    api.PluginTrimEndFrames(id, 0);
    api.PluginInsertDelay(id, 0, 1022);
    CHECK(api.PluginGetFrameCount(id) == 1023);
    const int last = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_HEADSET);
    CHECK(last > other);
    api.PluginSetCurrentFrame(id, 1022);
    api.PluginDuplicateFirstFrameName(name, 1024); // Fits this clip, exceeds the session.
    api.PluginInsertDelay(id, 0, 1);
    api.PluginDuplicateFrames(last);
    api.PluginDuplicateMirrorFrames(last);
    CHECK(api.PluginGetFrameCount(id) == 1023 && api.PluginGetCurrentFrame(id) == 1022);
    CHECK(api.PluginGetFrameCount(last) == 1);
    CHECK(api.PluginReverse(other) == other && api.PluginGet1DColor(other, 0, 4) == 2560);
    api.PluginCloseAll();
}

void timeline(Api& api) {
    CHECK(api.PluginMirrorHorizontally(0) == -1);
    CHECK(api.PluginMirrorVertically(0) == -1 && api.PluginReverse(0) == -1);
    OK(api.Init());
    timeline_sequence(api);
    timeline_grid(api);
    timeline_layouts(api);
    timeline_limits(api);
    OK(api.UnInit());
}
