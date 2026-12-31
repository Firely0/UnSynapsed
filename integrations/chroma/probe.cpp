// Compile separately from the client. Never call Init or send a request.
// Pass the absolute path of the trusted UnSynapsed library you distribute.
#include "UnSynapsedChromaLoader.h"
#include <cstdio>
#include <filesystem>
#include <system_error>
#ifndef _WIN32
#include <dlfcn.h>
#endif

using namespace unsynapsed::chroma;

static int inspect(const Bindings& api) {
    int result = 0;
    for (const auto profile : Bindings::profiles) {
        const auto capability = api.check(profile);
        switch (capability.state) {
            case Availability::ready:
                std::printf("%s ready\n", capability.name);
                break;
            case Availability::missing:
                std::printf("%s missing %s\n", capability.name, capability.missing);
                result = 1;
                break;
            case Availability::unsupported_platform:
                std::printf("%s unavailable on this platform\n", capability.name);
                break;
        }
    }
    return result;
}

#ifdef _WIN32
int wmain(int argc, wchar_t** argv) {
#else
int main(int argc, char** argv) {
#endif
    const auto path = argc == 2 ? std::filesystem::path(argv[1]) : std::filesystem::path{};
    std::error_code error;
    if (!path.is_absolute() || !std::filesystem::is_regular_file(path, error)) {
        std::fprintf(stderr, "Pass the absolute path to your trusted UnSynapsed client library.\n");
        return 2;
    }
#ifdef _WIN32
    const auto module = LoadLibraryExW(path.c_str(), nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
#else
    const auto module = dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL);
#endif
    if (!module) {
        std::fprintf(stderr, "Cannot load the library. Check the file, architecture and dependencies.\n");
        return 2;
    }
    const int result = inspect(Bindings::load([module](const char* name) {
#ifdef _WIN32
        return GetProcAddress(module, name);
#else
        return dlsym(module, name);
#endif
    }));
#ifdef _WIN32
    if (!FreeLibrary(module)) return 2;
#else
    if (dlclose(module)) return 2;
#endif
    return result;
}
