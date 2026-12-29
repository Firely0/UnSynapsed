// Execute through the dynamic ABI. The loopback fixture verifies the only
// publications are plays, resumes and explicitly requested previews.
namespace layer_test {
constexpr auto source_name = USC_TEXT("Layer 雪");
constexpr auto target_name = USC_TEXT("Target 🎨");
constexpr int low = std::numeric_limits<int>::min();
constexpr int high = std::numeric_limits<int>::max();

int named(Api& api, int type, int device, const USC_Char* name) {
    const int temp = api.PluginCreateAnimationInMemory(type, device);
    CHECK(temp >= 0);
    const int id = api.PluginCopyAnimation(temp, name);
    CHECK(id > temp && api.PluginCloseAnimation(temp) == temp);
    return id;
}

void masks(Api& api) {
    using Strip = std::array<int, 5>;
    using Sequence = std::array<Strip, 4>;
    struct Pair { Strip a, b; };
    // Cover all four black/nonblack combinations and limit the channels
    // independently. The two source frames also have different masks.
    constexpr Strip base{0, 0, 0x123456, 0xef2050, 0x2001ff};
    constexpr Pair input{{0, 5, 0, 0x20f010, 0x00ffee}, {0, 9, 0x0a0a0a, 0xf00140, 0xeeeeee}};
    constexpr Pair lit{{0, 5, 0x123456, 0x20f010, 0x00ffee}, input.b};
    constexpr Pair black{{0, 0, 0, 0xef2050, 0x2001ff}, base};
    constexpr Pair both{{0, 0, 0x123456, 0x20f010, 0x00ffee}, {0, 0, 0x0a0a0a, 0xf00140, 0xeeeeee}};
    constexpr Pair empty{{0, 5, 0x123456, 0xef2050, 0x2001ff}, {0, 9, 0x123456, 0xef2050, 0x2001ff}};
    constexpr Pair sum{{0, 5, 0x123456, 0xffff60, 0x20ffff}, {0, 9, 0x1c3e60, 0xff2190, 0xffefff}};
    constexpr Pair sum_target{{0, 0, 0x123456, 0xffff60, 0x20ffff}, {0, 0, 0x1c3e60, 0xff2190, 0xffefff}};
    constexpr Pair diff{{0, 0, 0x123456, 0xcf0040, 0x200011}, {0, 0, 0x082a4c, 0x001f10, 0x000011}};

    const int source = named(api, USC_1D, USC_1D_LINK, source_name);
    const int target = named(api, USC_1D, USC_1D_LINK, target_name);
    CHECK(api.PluginUpdateFrame(source, 0, 1, input.a.data(), 5, nullptr, 0) == source);
    CHECK(api.PluginAddFrame(source, 2, input.b.data(), 5) == source);
    api.PluginMakeBlankFrames(target, 4, 60, 0);
    api.PluginSetCurrentFrame(target, 1);
    const auto strip = [&](int id, int frame, float duration) {
        float seconds = 0;
        Strip actual{};
        CHECK(api.PluginGetFrame(id, frame, &seconds, actual.data(), 5, nullptr, 0) == id);
        CHECK(seconds == duration);
        return actual;
    };
    const auto verify = [&](Sequence expected, auto by_id, auto by_name, auto... args) {
        for (bool use_name : {false, true}) {
            for (int i = 0; i < 4; ++i)
                CHECK(api.PluginUpdateFrame(target, i, 60, base.data(), 5, nullptr, 0) == target);
            if (use_name) by_name(source_name, target_name, args...);
            else by_id(source, target, args...);
            CHECK(api.PluginGetFrameCount(target) == 4 && api.PluginGetCurrentFrame(target) == 1);
            CHECK(strip(source, 0, 1) == input.a && strip(source, 1, 2) == input.b);
            for (int i = 0; i < 4; ++i)
                CHECK(strip(target, i, 60) == expected[static_cast<size_t>(i)]);
        }
    };
    const auto single = [&](Pair p, auto id, auto name) {
        verify({base, base, p.a, base}, id, name, 2);
    };
    const auto shifted = [&](Pair p, auto id, auto name) {
        verify({base, p.a, base, base}, id, name, 0, 1);
        verify({base, base, base, p.b}, id, name, 1, 2);
    };
    const auto all = [&](Pair p, auto id, auto name) {
        verify({p.a, p.b, p.a, p.b}, id, name);
    };
    const auto once = [&](Pair p, auto id, auto name) {
        verify({base, p.a, p.b, base}, id, name, 1);
    };
    single(input, api.PluginCopyAllKeys, api.PluginCopyAllKeysName);
    single(lit, api.PluginCopyNonZeroAllKeys, api.PluginCopyNonZeroAllKeysName);
    shifted(lit, api.PluginCopyNonZeroAllKeysOffset, api.PluginCopyNonZeroAllKeysOffsetName);
    all(lit, api.PluginCopyNonZeroAllKeysAllFrames, api.PluginCopyNonZeroAllKeysAllFramesName);
    once(lit, api.PluginCopyNonZeroAllKeysAllFramesOffset, api.PluginCopyNonZeroAllKeysAllFramesOffsetName);
    single(black, api.PluginCopyZeroAllKeys, api.PluginCopyZeroAllKeysName);
    shifted(black, api.PluginCopyZeroAllKeysOffset, api.PluginCopyZeroAllKeysOffsetName);
    all(black, api.PluginCopyZeroAllKeysAllFrames, api.PluginCopyZeroAllKeysAllFramesName);
    once(black, api.PluginCopyZeroAllKeysAllFramesOffset, api.PluginCopyZeroAllKeysAllFramesOffsetName);
    single(both, api.PluginCopyNonZeroTargetAllKeys, api.PluginCopyNonZeroTargetAllKeysName);
    shifted(both, api.PluginCopyNonZeroTargetAllKeysOffset, api.PluginCopyNonZeroTargetAllKeysOffsetName);
    all(both, api.PluginCopyNonZeroTargetAllKeysAllFrames, api.PluginCopyNonZeroTargetAllKeysAllFramesName);
    once(both, api.PluginCopyNonZeroTargetAllKeysAllFramesOffset,
        api.PluginCopyNonZeroTargetAllKeysAllFramesOffsetName);
    single(empty, api.PluginCopyZeroTargetAllKeys, api.PluginCopyZeroTargetAllKeysName);
    all(empty, api.PluginCopyZeroTargetAllKeysAllFrames, api.PluginCopyZeroTargetAllKeysAllFramesName);
    all(empty, api.PluginCopyNonZeroTargetZeroAllKeysAllFrames,
        api.PluginCopyNonZeroTargetZeroAllKeysAllFramesName);
    single(sum, api.PluginAddNonZeroAllKeys, api.PluginAddNonZeroAllKeysName);
    shifted(sum, api.PluginAddNonZeroAllKeysOffset, api.PluginAddNonZeroAllKeysOffsetName);
    all(sum, api.PluginAddNonZeroAllKeysAllFrames, api.PluginAddNonZeroAllKeysAllFramesName);
    once(sum, api.PluginAddNonZeroAllKeysAllFramesOffset, api.PluginAddNonZeroAllKeysAllFramesOffsetName);
    shifted(sum_target, api.PluginAddNonZeroTargetAllKeysOffset, api.PluginAddNonZeroTargetAllKeysOffsetName);
    all(sum_target, api.PluginAddNonZeroTargetAllKeysAllFrames,
        api.PluginAddNonZeroTargetAllKeysAllFramesName);
    once(sum_target, api.PluginAddNonZeroTargetAllKeysAllFramesOffset,
        api.PluginAddNonZeroTargetAllKeysAllFramesOffsetName);
    single(diff, api.PluginSubtractNonZeroAllKeys, api.PluginSubtractNonZeroAllKeysName);
    shifted(diff, api.PluginSubtractNonZeroAllKeysOffset, api.PluginSubtractNonZeroAllKeysOffsetName);
    all(diff, api.PluginSubtractNonZeroAllKeysAllFrames, api.PluginSubtractNonZeroAllKeysAllFramesName);
    once(diff, api.PluginSubtractNonZeroAllKeysAllFramesOffset,
        api.PluginSubtractNonZeroAllKeysAllFramesOffsetName);
    shifted(diff, api.PluginSubtractNonZeroTargetAllKeysOffset,
        api.PluginSubtractNonZeroTargetAllKeysOffsetName);
    all(diff, api.PluginSubtractNonZeroTargetAllKeysAllFrames,
        api.PluginSubtractNonZeroTargetAllKeysAllFramesName);
    once(diff, api.PluginSubtractNonZeroTargetAllKeysAllFramesOffset,
        api.PluginSubtractNonZeroTargetAllKeysAllFramesOffsetName);
    api.PluginCloseAll();
}

void overlap(Api& api) {
    const int id = named(api, USC_1D, USC_1D_LINK, target_name);
    api.PluginMakeBlankFrames(id, 4, 60, 0);
    for (int i = 0; i < 4; ++i) api.PluginFillColor(id, i, 1 << i);
    const auto expect = [&](std::array<int, 4> values) {
        CHECK(api.PluginGetFrameCount(id) == 4 && api.PluginGetCurrentFrame(id) == 2);
        for (int i = 0; i < 4; ++i)
            CHECK(api.PluginGet1DColor(id, i, 4) == values[static_cast<size_t>(i)]);
    };
    CHECK(api.PluginLoadAnimation(id) == id);
    api.PluginSetIdleAnimation(id);
    api.PluginPlayAnimationFrame(id, 2, true);
    api.PluginUseIdleAnimation(USC_IDLE_LINK, true);
    api.PluginCopyNonZeroAllKeysAllFramesOffset(id, id, 1);
    expect({1, 1, 2, 4});
    CHECK(api.PluginIsPlaying(id) && api.PluginHasAnimationLoop(id));
    api.PluginPauseAnimation(id);
    api.PluginAddNonZeroAllKeysAllFramesOffsetName(target_name, target_name, -1);
    expect({2, 3, 6, 4});

    const int other = api.PluginCreateAnimationInMemory(USC_1D, USC_1D_HEADSET);
    CHECK(other > id);
    api.PluginCopyAllKeys(other, id, 0); // Same dimensions, different device.
    api.PluginCopyAllKeysName(USC_TEXT("closed.chroma"), target_name, 0);
    const USC_Char malformed[]{0xd800, 0};
    const std::vector<USC_Char> unterminated(1024, 'x');
    api.PluginCopyZeroAllKeysAllFramesName(nullptr, target_name);
    api.PluginAddNonZeroAllKeysAllFramesName(target_name, malformed);
    api.PluginCopyAllKeysName(unterminated.data(), target_name, 0);
    api.PluginCopyNonZeroAllKeysOffset(id, id, -1, 1);
    api.PluginAddNonZeroAllKeysOffset(id, id, 4, -1);
    for (int out : {low, high, 4, -4}) {
        api.PluginAddNonZeroAllKeysAllFramesOffset(id, id, out);
        api.PluginSubtractNonZeroTargetAllKeysOffset(id, id, 1, out);
        api.PluginAddNonZeroAllKeys(id, id, out);
    }
    CHECK(api.PluginGetAnimationCount() == 2);
    CHECK(api.PluginIsAnimationPaused(id) && api.PluginHasAnimationLoop(id));
    expect({2, 3, 6, 4});
    api.PluginResumeAnimation(id, true); // Must publish 6, never the cached 4.
    api.PluginSubtractNonZeroAllKeysOffset(id, id, 1, -1);
    expect({0, 3, 6, 4});
    CHECK(api.PluginStopAnimation(id) == id);
    // Idle playback must still use the edited clip, starting at frame 0.
    CHECK(!api.PluginIsPlaying(id) && api.PluginGetCurrentFrame(id) == 2);
    api.PluginUseIdleAnimation(USC_IDLE_LINK, false);
    api.PluginCloseAll();
}

void keys(Api& api, int device) {
    const int source = named(api, USC_2D, device, source_name);
    const int target = named(api, USC_2D, device, target_name);
    const int border = device == USC_2D_KEYBOARD_EXTENDED ? 1 : 0;
    constexpr int w = 0x0203, a = 0x0302, last = 0x0515;
    constexpr int list[]{w, a, w}; // A duplicate key is harmless.
    api.PluginMakeBlankFrames(source, 2, 10, 7);
    api.PluginSet2DColor(source, 0, 2 + border, 3 + border, 11);
    api.PluginSet2DColor(source, 1, 2 + border, 3 + border, 12);
    api.PluginSet2DColor(source, 1, 5 + border, 21 + border, 13);
    api.PluginSetKeyColor(source, 0, a, 0);
    api.PluginSetKeyColor(source, 1, a, 21);
    api.PluginSetKeyColor(source, 0, last, 22);
    const auto reset = [&] { api.PluginMakeBlankFrames(target, 3, 60, 30); };
    const auto expect = [&](int key, int first, int second, int third) {
        CHECK(api.PluginGetKeyColor(target, 0, key) == first);
        CHECK(api.PluginGetKeyColor(target, 1, key) == second);
        CHECK(api.PluginGetKeyColor(target, 2, key) == third);
    };
    reset();
    api.PluginCopyKeyColor(source, target, 0, w);
    api.PluginCopyKeyColorName(source_name, target_name, 1, w);
    api.PluginCopyKeyColorOffset(source, target, 1, w, 1);
    expect(w, 11, 12, 12);
    api.PluginCopyKeyColorAllFrames(source, target, last);
    api.PluginCopyKeyColorAllFramesName(source_name, target_name, a);
    expect(last, 22, 13, 22);
    expect(a, 0, 21, 0);

    reset();
    api.PluginCopyKeyColorAllFramesOffset(source, target, a, 1);
    api.PluginCopyKeyColorAllFramesOffsetName(source_name, target_name, last, 0);
    expect(a, 30, 0, 21);
    expect(last, 22, 13, 30); // Offset zero still copies one pass.
    api.PluginCopyNonZeroKeyColor(source, target, 1, w);
    api.PluginCopyNonZeroKeyColorName(source_name, target_name, 2, w);
    api.PluginCopyNonZeroKeyColor(source, target, 0, a);
    api.PluginCopyZeroKeyColorName(source_name, target_name, 1, w);
    expect(w, 30, 12, 11);
    expect(a, 30, 0, 21);
    api.PluginCopyZeroKeyColor(source, target, 0, a);
    api.PluginCopyZeroKeyColorName(source_name, target_name, 2, a);
    expect(a, 0, 0, 0);

    reset();
    api.PluginCopyKeysColor(source, target, 0, list, 3);
    api.PluginCopyKeysColorName(source_name, target_name, 1, list, 3);
    expect(w, 11, 12, 30);
    expect(a, 0, 21, 30);
    api.PluginCopyKeysColorOffset(source, target, 1, 0, list, 3);
    api.PluginCopyKeysColorOffsetName(source_name, target_name, 0, 2, list, 3);
    expect(w, 12, 12, 11);
    expect(a, 21, 21, 0);
    CHECK(api.PluginGet2DColor(target, 0, 2 + border, 3 + border) == 30);

    reset();
    const int invalid[]{w, a, 0x0600};
    api.PluginCopyKeysColorAllFrames(source, target, invalid, 3);
    api.PluginCopyKeysColorAllFramesName(source_name, target_name, nullptr, 1);
    for (int bad : {low, -1, 0, 133, high})
        api.PluginCopyKeysColorAllFrames(source, target, list, bad);
    for (int bad : {low, -1, 0x0016, 0x0600, high})
        api.PluginCopyKeyColorAllFrames(source, target, bad);
    api.PluginCopyKeysColorOffset(source, target, low, high, list, 3);
    api.PluginCopyKeysColorOffset(source, target, high, low, list, 3);
    api.PluginCopyKeysColorOffset(source, target, 2, 0, list, 3);
    api.PluginCopyKeysColorOffset(source, target, 1, -1, list, 3);
    expect(w, 30, 30, 30);
    expect(a, 30, 30, 30);
    api.PluginCopyKeysColorAllFrames(source, target, list, 3);
    api.PluginCopyKeysColorAllFramesName(source_name, target_name, &last, 1);
    expect(w, 11, 12, 11);
    expect(a, 0, 21, 0);
    expect(last, 22, 13, 22);

    // A full copy removes stale W, carries the explicit black A and keeps
    // the target duration. Masked arithmetic reads its original background.
    api.PluginCopyAllKeys(source, target, 0);
    CHECK(api.PluginGetFrameDuration(target, 0) == 60);
    api.PluginSet2DColor(target, 0, 2 + border, 3 + border, 40);
    expect(w, 40, 12, 11);
    expect(a, 0, 21, 0);
    reset();
    api.PluginSetKeyColor(target, 0, w, 50);
    CHECK(api.PluginLoadAnimation(target) == target);
    api.PluginAddNonZeroTargetAllKeysAllFrames(source, target);
    expect(w, 50, 42, 41);
    expect(last, 52, 43, 52);
    expect(a, 37, 51, 37);
    api.PluginCopyZeroAllKeys(source, target, 0);
    expect(a, 0, 51, 37);
    CHECK(api.PluginPreviewFrame(target, 0) == target);
    api.PluginCloseAll();
}

void surfaces(Api& api) {
    struct Layout { int type, device, count; };
    constexpr Layout layouts[]{
        {USC_1D, USC_1D_LINK, 5}, {USC_1D, USC_1D_HEADSET, 5}, {USC_1D, USC_1D_MOUSEPAD, 15},
        {USC_2D, USC_2D_KEYBOARD, 132}, {USC_2D, USC_2D_KEYBOARD_EXTENDED, 192},
        {USC_2D, USC_2D_MOUSE, 63}, {USC_2D, USC_2D_KEYPAD, 20}
    };
    for (const auto& layout : layouts) {
        const int source = api.PluginCreateAnimationInMemory(layout.type, layout.device);
        const int target = api.PluginCreateAnimationInMemory(layout.type, layout.device);
        CHECK(source >= 0 && target > source);
        api.PluginMakeBlankFrames(source, 4, 7, 1);
        api.PluginMakeBlankFrames(target, 2, 10, 2);
        int colors[192]{};
        for (int i = 0; i < layout.count; ++i) colors[i] = i + 3;
        CHECK(api.PluginUpdateFrame(source, 2, 7, colors, layout.count, nullptr, 0) == source);

        // The longer source is clipped on the left, then on the right.
        // Neither a leading nor a trailing frame should wrap onto frame 0.
        api.PluginCopyNonZeroAllKeysAllFramesOffset(source, target, -2);
        api.PluginAddNonZeroAllKeysAllFramesOffset(source, target, 1);
        CHECK(api.PluginGetFrameCount(target) == 2);
        for (int frame : {0, 1}) {
            float seconds = 0;
            int result[192]{};
            CHECK(api.PluginGetFrame(target, frame, &seconds, result, layout.count, nullptr, 0) == target);
            CHECK(seconds == 10);
            for (int i = 0; i < layout.count; ++i) CHECK(result[i] == (frame ? 2 : colors[i]));
        }
        api.PluginCloseAll();
    }
}

void limits(Api& api) {
    const int source = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    const int target = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD_EXTENDED);
    const int ordinary = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_KEYBOARD);
    CHECK(source >= 0 && target > source && ordinary > target);
    api.PluginFillColor(source, 0, 51);
    api.PluginCopyAllKeys(source, ordinary, 0);
    api.PluginCopyKeyColor(source, ordinary, 0, 0x0515);
    CHECK(api.PluginGetKeyColor(ordinary, 0, 0x0515) == 0);
    CHECK(api.PluginCloseAnimation(ordinary) == ordinary);

    api.PluginMakeBlankFrames(source, 1024, 1, 51);
    api.PluginMakeBlankFrames(target, 1024, 2, 23);
    CHECK(api.PluginGetFrameCount(target) == 1024);
    int list[132]{};
    for (int i = 0; i < 132; ++i) list[i] = ((i / 22) << 8) | (i % 22);
    api.PluginAddNonZeroAllKeysAllFrames(source, target);
    api.PluginCopyKeysColorAllFrames(source, target, list, 132);
    CHECK(api.PluginGet2DColor(target, 1023, 7, 23) == 74);
    CHECK(api.PluginGetKeyColor(target, 1023, 0x0515) == 51);
    CHECK(api.PluginGetKeyColor(target, 0, 0) == 51);
    CHECK(api.PluginGetFrameCount(source) == 1024 && api.PluginGetFrameDuration(target, 0) == 2);
    api.PluginCloseAll();
}

void concurrent(Api& api) {
    const int first = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_MOUSE);
    const int second = api.PluginCreateAnimationInMemory(USC_2D, USC_2D_MOUSE);
    CHECK(first >= 0 && second > first);
    api.PluginMakeBlankFrames(first, 3, 1, 1);
    api.PluginMakeBlankFrames(second, 3, 1, 2);
    const int old = api.PluginCopyAnimation(first, source_name);
    const int target = api.PluginCopyAnimation(second, target_name);
    CHECK(old > second && target > old);
    std::thread replacing([&] {
        for (int i = 0; i < 100; ++i)
            CHECK(api.PluginCopyAnimation(i % 2 ? first : second, source_name) > target);
    });
    for (int i = 0; i < 100; ++i) {
        api.PluginFillColorAllFrames(target, 0);
        api.PluginCopyNonZeroAllKeysAllFramesName(source_name, target_name);
        // Name resolution and editing must see the same generation, even
        // when a replacement occurs during a caller's sequence of edits.
        const int value = api.PluginGet2DColor(target, 0, 0, 0);
        CHECK(value == 1 || value == 2);
        CHECK(api.PluginGet2DColor(target, 2, 8, 6) == value);
    }
    replacing.join();
    api.PluginFillColorAllFrames(target, 0);
    api.PluginCopyNonZeroAllKeysAllFrames(old, target);
    CHECK(api.PluginGet2DColor(target, 0, 0, 0) == 0);
    api.PluginCloseAll();
}
} // namespace layer_test

void layers(Api& api) {
    api.PluginCopyNonZeroAllKeysAllFrames(1, 2);
    CHECK(api.PluginGetAnimationCount() == -1);
    OK(api.Init());
    layer_test::masks(api);
    layer_test::overlap(api);
    layer_test::keys(api, USC_2D_KEYBOARD);
    layer_test::keys(api, USC_2D_KEYBOARD_EXTENDED);
    layer_test::surfaces(api);
    layer_test::limits(api);
    layer_test::concurrent(api);
    OK(api.UnInit());
}
