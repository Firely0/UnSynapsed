// Runs against both the isolated Rust inventory and the Python listener.
void selectors(Api& api) {
    const auto check_counts = [&](uint32_t mask, std::array<uint32_t, 8> counts) {
        USC_AppInfo app{USC_TEXT("Selector counts"), {}, {}, mask, USC_GAME};
        OK(api.InitSDK(&app));
        uint32_t total = 0;
        for (uint32_t type = 1; type <= counts.size(); ++type) {
            USC_DeviceInfo info{type, UINT32_MAX};
            OK(api.IsConnected(&info));
            CHECK(info.type == type && info.connected == counts[type - 1]);
            total += info.connected;
        }
        USC_DeviceInfo all{USC_DEVICE_ALL, UINT32_MAX};
        OK(api.PluginCoreIsConnected(&all));
        CHECK(all.type == USC_DEVICE_ALL && all.connected == total);
        for (uint32_t type : {0u, 9u, UINT32_MAX}) {
            USC_DeviceInfo info{type, 42};
            EXPECT(api.IsConnected(&info), USC_NOT_SUPPORTED);
            CHECK(info.type == type && info.connected == 42);
        }
        OK(api.UnInit());
    };
    check_counts(USC_SUPPORT_ALL, {2, 1, 1, 1, 1, 2, 2, 1});
    check_counts(USC_SUPPORT_KEYBOARD | USC_SUPPORT_HEADSET, {2, 0, 1, 0, 0, 1, 1, 0});
    check_counts(USC_SUPPORT_LINK, {0, 0, 0, 0, 0, 1, 1, 1});
    check_counts(USC_SUPPORT_MOUSE, {0, 1, 0, 0, 0, 0, 0, 0});
}

void bad_selectors(Api& api) {
    USC_AppInfo app{USC_TEXT("Invalid counts"), {}, {}, USC_SUPPORT_KEYBOARD, USC_GAME};
    OK(api.InitSDK(&app));
    USC_DeviceInfo info{USC_DEVICE_SYSTEM, 55};
    for (int i = 0; i < 7; ++i) {
        EXPECT(api.PluginCoreIsConnected(&info), USC_INVALID_DATA);
        CHECK(info.type == USC_DEVICE_SYSTEM && info.connected == 55);
    }
    OK(api.IsConnected(&info));
    CHECK(info.type == USC_DEVICE_SYSTEM && info.connected == UINT32_MAX);
    OK(api.IsConnected(&info));
    CHECK(info.type == USC_DEVICE_SYSTEM && info.connected == 0);
    OK(api.UnInit());
}
