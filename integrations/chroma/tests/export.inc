// The runner creates a dedicated directory with the fixtures below.
// Only explicit create/save calls may publish .chroma files.
void export_files(Api& api) {
    CHECK(fs::is_directory("exports") && fs::is_regular_file("exports/existing.chroma"));
    constexpr auto blank = USC_TEXT("exports/blank.chroma");
    CHECK(api.PluginCreateAnimation(blank, 0, 0) == -1);
    OK(api.Init());
    CHECK(api.PluginCreateAnimation(nullptr, 0, 0) == -1);
    CHECK(api.PluginCreateAnimation(blank, 0, 3) == -1);
    for (auto name : {USC_TEXT("exports/no-extension"), USC_TEXT("exports/file.conf"),
                      USC_TEXT("exports/../bad.chroma"), USC_TEXT("exports/bad.chroma"),
                      USC_TEXT("exports/existing.chroma"), USC_TEXT("exports/missing/miss.chroma")}) {
        CHECK(api.PluginCreateAnimation(name, 1, 0) == -1);
        CHECK(api.PluginGetAnimationCount() == 0);
    }
#ifndef _WIN32
    CHECK(api.PluginCreateAnimation(USC_TEXT("exports/link/dir.chroma"), 0, 0) == -1);
    CHECK(api.PluginCreateAnimation(USC_TEXT("exports/alias.chroma"), 0, 0) == -1);
#else
    CHECK(api.PluginCreateAnimation(USC_TEXT("exports/existing.chroma:other.chroma"), 0, 0) == -1);
    CHECK(api.PluginCreateAnimation(USC_TEXT("C:drive-relative.chroma"), 0, 0) == -1);
    for (auto name : {USC_TEXT("exports/CON.chroma"), USC_TEXT("exports/aux .backup.chroma"),
                      USC_TEXT("exports/Com2.chroma"), USC_TEXT("exports/lpt\u00b2.More.chroma")})
        CHECK(api.PluginCreateAnimation(name, 0, 0) == -1);
#endif

    const int first = api.PluginCreateAnimation(blank, 0, 0);
    CHECK(first > 0 && api.PluginGetFrameCount(first) == 1);
    CHECK(api.PluginCreateAnimation(blank, 0, 0) == -1);
    CHECK(api.PluginCloseAnimation(first) == first);
    CHECK(api.PluginCreateAnimation(blank, 0, 0) == -1);
    CHECK(api.PluginGetAnimationCount() == 0);
    CHECK(api.PluginSaveAnimation(first, USC_TEXT("exports/gone.chroma")) == -1);
    CHECK(api.PluginSaveAnimationName(nullptr, blank) == -1);

    constexpr const USC_Char* names[]{
        USC_TEXT("exports/link.chroma"), USC_TEXT("exports/headset.chroma"), USC_TEXT("exports/mat.chroma"),
        USC_TEXT("exports/keyboard.chroma"), USC_TEXT("exports/keypad.chroma"), USC_TEXT("exports/mouse.chroma"),
        USC_TEXT("exports/extended.CHROMA")
    };
    for (int n = 0; n < 7; ++n) {
        const int type = n < 3 ? 0 : 1;
        const int device = n < 3 ? n : n - 3;
        const auto name = names[n];
        const int id = api.PluginCreateAnimation(name, type, device);
        CHECK(id > first && api.PluginGetAnimation(name) == id);
        api.PluginMakeBlankFrames(id, 2, 0.5f, 0x563412);
        api.PluginFillColor(id, 1, 0x234567);
        if (n == 3 || n == 6) {
            api.PluginSetKeyColor(id, 0, 0, 0);
            api.PluginSetKeyColor(id, 1, 0x0515, 0x030201);
        }
        CHECK(api.PluginSaveAnimation(id, name) == id);
        CHECK(api.PluginSaveAnimationName(name, name) == id);
        if (n == 3 || n == 6) {
            const int inset = n == 6;
            CHECK(api.PluginGet2DColor(id, 0, inset, inset) == 0x563412);
            CHECK(api.PluginGetKeyColor(id, 0, 0) == 0);
        }
        CHECK(api.PluginCloseAnimation(id) == id);
        const int reopened = api.PluginOpenAnimation(name);
        CHECK(reopened > id && api.PluginGetFrameCount(reopened) == 2);
        CHECK(api.PluginSaveAnimation(reopened, name) == -1); // reads confer no rights
        if (n == 3 || n == 6) {
            CHECK(api.PluginGetKeyColor(reopened, 0, 0) == 0);
            CHECK(api.PluginGetKeyColor(reopened, 1, 0x0515) == 0x030201);
        }
    }

    // A byte-for-byte replacement still belongs to its new creator.
    constexpr auto shared = USC_TEXT("exports/owner.chroma");
    const int old = api.PluginCreateAnimation(shared, 0, 0);
    CHECK(old > 0);
    fs::rename("exports/owner.chroma", "exports/original.chroma");
    const int fresh = api.PluginCreateAnimationInMemory(0, 0);
    CHECK(fresh > old && api.PluginSaveAnimation(fresh, shared) == fresh);
    api.PluginFillColor(old, 0, 42);
    CHECK(api.PluginSaveAnimation(old, shared) == -1);
    CHECK(api.PluginSaveAnimation(fresh, shared) == fresh);

    constexpr auto copy = USC_TEXT("exports/copy.chroma");
    const int id = api.PluginGetAnimation(names[0]);
    CHECK(api.PluginSaveAnimationName(names[0], copy) == id);
    CHECK(api.PluginSaveAnimation(id, USC_TEXT("exports/existing.chroma")) == -1);
    CHECK(api.PluginSaveAnimation(id, blank) == -1);
    CHECK(api.PluginSaveAnimation(id, copy) == id);
    fs::copy_file("exports/copy.chroma", "exports/before.chroma");
    fs::copy_file("exports/existing.chroma", "exports/copy.chroma", fs::copy_options::overwrite_existing);
    CHECK(api.PluginSaveAnimation(id, copy) == -1);
    api.PluginMakeBlankFrames(id, 2, 1801.f, 0xff);
    CHECK(api.PluginSaveAnimation(id, USC_TEXT("exports/long.chroma")) == -1);
    // In-memory edits and files use the source duration. A short frame
    // must never be silently rewritten to the display interval.
    constexpr auto timing = USC_TEXT("exports/timing.chroma");
    api.PluginMakeBlankFrames(id, 2, 0.010f, 0x030201);
    int timing_colors[5]{11, 12, 13, 14, 15};
    CHECK(api.PluginUpdateFrame(id, 1, 0.125f, timing_colors, 5, nullptr, 0) == id);
    CHECK(api.PluginSaveAnimation(id, timing) == id);
    CHECK(api.PluginGetFrameDuration(id, 0) == 0.010f);
    const int imported = api.PluginOpenAnimation(timing);
    CHECK(imported > id && api.PluginGetFrameDuration(imported, 0) == 0.010f);
    CHECK(api.PluginGetFrameDuration(imported, 1) == 0.125f);
    CHECK(api.PluginSaveAnimation(imported, USC_TEXT("exports/roundtrip.chroma")) == imported);
    api.PluginMakeBlankFrames(id, 1, 0.001f, 0x030201);
    const auto destination = USC_TEXT("exports/\u96ea.chroma");
    std::atomic<int> winner = -1;
    std::thread writer([&] { winner = api.PluginSaveAnimation(id, destination); });
    const int rival = api.PluginGetAnimation(names[1]);
    const int result = api.PluginSaveAnimation(rival, destination);
    writer.join();
    CHECK((winner == id && result == -1) || (winner == -1 && result == rival));
    OK(api.UnInit());
}
