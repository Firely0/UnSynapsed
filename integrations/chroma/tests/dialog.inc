// The same handshake runs against the Rust host and a scripted loopback
// peer. The harness creates a private working directory and supplies a clip.
constexpr auto receive_path = USC_TEXT("receive.chroma");
constexpr USC_AppInfo editor_app{USC_TEXT("Editor test"), {}, {}, USC_SUPPORT_KEYBOARD, USC_GAME};

void editor_dialog(Api& api) {
    CHECK(!api.PluginIsDialogOpen() && api.PluginIsDialogOpenD() == 0);
    CHECK(api.PluginOpenEditorDialog(receive_path) == -1);
    OK(api.InitSDK(&editor_app));
    CHECK(!api.PluginIsDialogOpen() && api.PluginIsDialogOpenD() == 0);
    CHECK(api.PluginOpenEditorDialog(receive_path) == -1);
    std::puts("READY");
    std::fflush(stdout);
    CHECK(std::getchar() == 'G');
    CHECK(api.PluginOpenEditorDialogAndPlay(receive_path) == 0);
    CHECK(api.PluginIsDialogOpen() && api.PluginIsDialogOpenD() == 1);
    CHECK(api.PluginOpenEditorDialogD(receive_path) == -1);
    CHECK(api.PluginGetAnimationCount() == 0);
    std::puts("OPEN");
    std::fflush(stdout);
    CHECK(std::getchar() == 'C');
    CHECK(!api.PluginIsDialogOpen() && api.PluginIsDialogOpenD() == 0);
    CHECK(api.PluginOpenEditorDialogAndPlayD(receive_path) == -1);
    OK(api.UnInit());
    CHECK(!api.PluginIsDialogOpen() && api.PluginIsDialogOpenD() == 0);
}

void editor_files(Api& api) {
    auto app = editor_app;
    app.supported |= USC_SUPPORT_LINK;
    OK(api.InitSDK(&app));
    for (auto path : {
        USC_TEXT("bad-version.chroma"), USC_TEXT("bad-tag.chroma"), USC_TEXT("unsupported.chroma"),
        USC_TEXT("empty.chroma"), USC_TEXT("invalid-count.chroma"), USC_TEXT("over-limit.chroma"),
        USC_TEXT("trailing.chroma"), USC_TEXT("short.chroma"), USC_TEXT("reserved.chroma"),
        USC_TEXT("nan.chroma"), USC_TEXT("negative.chroma"), USC_TEXT("long.chroma"),
        USC_TEXT("receive.bin"), USC_TEXT("folder/../receive.chroma"), USC_TEXT("alias.chroma"),
        USC_TEXT("oversize.chroma")
    }) CHECK(api.PluginOpenEditorDialog(path) == -1);
    CHECK(api.PluginOpenEditorDialog(nullptr) == -1);
    // The editor can accept a longer file than the client's playback table.
    CHECK(api.PluginOpenAnimation(receive_path) == -1);
    CHECK(api.PluginOpenEditorDialog(receive_path) == 0);
    CHECK(api.PluginOpenEditorDialogD(USC_TEXT("雪 🎨.CHROMA")) == 0);
    CHECK(api.PluginOpenEditorDialogAndPlayD(USC_TEXT("雪 🎨.CHROMA")) == 0);
    CHECK(api.PluginGetAnimationCount() == 0);
    OK(api.UnInit());
}

void editor_denied(Api& api) {
    OK(api.InitSDK(&editor_app));
    CHECK(api.PluginOpenEditorDialog(receive_path) == -1);
    CHECK(api.PluginGetAnimationCount() == 0);
    OK(api.UnInit());
}
