// Only explicit application paths reach this file. Neither HTTP replies
// nor bytes read from a clip can cause another file to be opened.
#include "animation.h"
#include <filesystem>
#ifndef _WIN32
#include <cerrno>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace chroma {

struct FileId {
    uint64_t volume;
    uint64_t file;
    bool operator==(const FileId&) const = default;
};

struct LastExport {
    FileId id{};
    std::filesystem::path path;
    std::vector<uint8_t> bytes;
};

namespace {
namespace fs = std::filesystem;

[[noreturn]] void reject() {
    throw Error{USC_INVALID_DATA};
}

fs::path file_path(Text name) {
    constexpr Text suffix = USC_TEXT(".chroma");
    if (name.size() <= suffix.size() || name.starts_with(USC_TEXT("//")) ||
        name.starts_with(USC_TEXT("\\\\"))) reject();
    const auto tail = name.substr(name.size() - suffix.size());
    for (size_t i = 0; i < suffix.size(); ++i) {
        const auto c = tail[i];
        if ((c >= 'A' && c <= 'Z' ? c + ('a' - 'A') : c) != suffix[i]) reject();
    }
    fs::path path{std::basic_string<USC_Char>(name)};
    if (path.filename().native().size() <= suffix.size()) reject();
    for (const auto& part : path.relative_path())
        if (part == "..") reject();
    return path;
}

#ifdef _WIN32
// Literal paths avoid DOS translation by Win32. Never let a caller
// create a file ordinary Windows tools could mistake for a device.
bool reserved(std::wstring_view part) {
    part = part.substr(0, part.find(L'.'));
    while (!part.empty() && part.back() == L' ') part.remove_suffix(1);
    if (part.size() > 7) return false;
    std::wstring stem(part);
    for (auto& ch : stem)
        if (ch >= L'a' && ch <= L'z') ch -= L'a' - L'A';
    if (stem == L"CON" || stem == L"PRN" || stem == L"AUX" || stem == L"NUL"
        || stem == L"CONIN$" || stem == L"CONOUT$" || stem == L"CLOCK$") return true;
    return stem.size() == 4 && (stem.starts_with(L"COM") || stem.starts_with(L"LPT"))
        && std::wstring_view(L"0123456789\u00b9\u00b2\u00b3").find(stem[3]) != std::wstring_view::npos;
}

FileId identity(HANDLE handle) {
    BY_HANDLE_FILE_INFORMATION info{};
    if (!GetFileInformationByHandle(handle, &info) || info.nNumberOfLinks != 1) reject();
    return {info.dwVolumeSerialNumber, (uint64_t{info.nFileIndexHigh} << 32) | info.nFileIndexLow};
}

std::wstring local_name(const fs::path& path, bool creating) {
    // No device namespace, UNC, mapped share, drive-relative path
    // or alternate data stream. Resolve ordinary relative paths once.
    if (!path.is_absolute() && path.has_root_path()) reject();
    const auto absolute = fs::absolute(path).lexically_normal();
    const auto root = absolute.root_name().native();
    if (root.size() != 2 || root[1] != L':' || !absolute.is_absolute()) reject();
    const auto drive = GetDriveTypeW(absolute.root_path().c_str());
    if (drive != DRIVE_FIXED && drive != DRIVE_REMOVABLE && drive != DRIVE_RAMDISK) reject();
    auto current = absolute.root_path();
    for (const auto& part : absolute.relative_path()) {
        const auto& segment = part.native();
        if (segment.empty() || reserved(segment) || segment.back() == L' ' || segment.back() == L'.' ||
            segment.find_first_of(L":*?\"<>|") != std::wstring::npos) reject();
        current /= part;
        if (creating && current == absolute) continue;
        const auto prefix = L"\\\\?\\" + current.native();
        const DWORD attributes = GetFileAttributesW(prefix.c_str());
        if (attributes == INVALID_FILE_ATTRIBUTES) {
            // A packaged composite can exist entirely in memory.
            // Keep missing paths distinct from permission or format errors.
            const DWORD error = GetLastError();
            if (error == ERROR_FILE_NOT_FOUND || error == ERROR_PATH_NOT_FOUND)
                throw Error{USC_NOT_FOUND};
            reject();
        }
        if (attributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_OFFLINE))
            reject();
    }
    // Use the validated absolute drive path literally, including for
    // filenames that the DOS path parser would treat as device names.
    return L"\\\\?\\" + absolute.native();
}

class File {
    HANDLE handle = INVALID_HANDLE_VALUE;
public:
    File(const File&) = delete;
    File& operator=(const File&) = delete;
    explicit File(const fs::path& path) {
        const auto literal = local_name(path, false);
        handle = CreateFileW(literal.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
                             FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN, nullptr);
        if (handle == INVALID_HANDLE_VALUE) reject();
    }
    ~File() { CloseHandle(handle); }
    FileId id() const { return identity(handle); }

    size_t size() const {
        BY_HANDLE_FILE_INFORMATION info{};
        if (GetFileType(handle) != FILE_TYPE_DISK || !GetFileInformationByHandle(handle, &info) ||
            (info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT |
                                     FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_OFFLINE)) ||
            info.nFileSizeHigh) reject();
        return info.nFileSizeLow;
    }

    size_t read(uint8_t* out, size_t count) const {
        DWORD n = 0;
        if (!ReadFile(handle, out, static_cast<DWORD>(count), &n, nullptr)) reject();
        return n;
    }
};
#else
FileId identity(int fd) {
    struct stat info{};
    if (::fstat(fd, &info) || !S_ISREG(info.st_mode) || info.st_nlink != 1) reject();
    return {static_cast<uint64_t>(info.st_dev), static_cast<uint64_t>(info.st_ino)};
}

struct Descriptor {
    int fd = -1;
    Descriptor() = default;
    Descriptor(const Descriptor&) = delete;
    Descriptor& operator=(const Descriptor&) = delete;
    ~Descriptor() { if (fd >= 0) ::close(fd); }
    int directory(const fs::path& path) {
        int base = AT_FDCWD;
        constexpr int flags = O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK | O_NOCTTY;
        for (const auto& part : path.parent_path()) {
            if (part == ".") continue;
            const int opened = ::openat(base, part.c_str(), flags | O_DIRECTORY);
            if (opened < 0 && errno == ENOENT) throw Error{USC_NOT_FOUND};
            if (opened < 0) reject();
            if (fd >= 0) ::close(fd);
            fd = base = opened;
        }
        return base;
    }
};

class File {
    Descriptor file;
public:
    explicit File(const fs::path& path) {
        // Walk each supplied directory without following links. Open the
        // leaf nonblocking so a FIFO substituted after inspection can't
        // stall the game. Check the opened inode again before reading.
        Descriptor parent;
        const int base = parent.directory(path);
        const auto leaf = path.filename();
        struct stat before{}, after{};
        if (fstatat(base, leaf.c_str(), &before, AT_SYMLINK_NOFOLLOW)) {
            if (errno == ENOENT) throw Error{USC_NOT_FOUND};
            reject();
        }
        if (!S_ISREG(before.st_mode)) reject();
        file.fd = ::openat(base, leaf.c_str(), O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK | O_NOCTTY);
        if (file.fd < 0 || fstat(file.fd, &after) || !S_ISREG(after.st_mode) ||
            before.st_dev != after.st_dev || before.st_ino != after.st_ino ||
            after.st_size < 0 || static_cast<uint64_t>(after.st_size) > max_editor_bytes) reject();
        length = static_cast<size_t>(after.st_size);
    }
    FileId id() const { return identity(file.fd); }
    size_t size() const { return length; }
    size_t read(uint8_t* out, size_t count) const {
        ssize_t n;
        do { n = ::read(file.fd, out, count); } while (n < 0 && errno == EINTR);
        if (n < 0) reject();
        return static_cast<size_t>(n);
    }

private:
    size_t length = 0;
};
#endif

std::vector<uint8_t> read_bytes(const fs::path& path, const FileId* expected = nullptr,
                                size_t limit = max_file_bytes) {
    const File file(path);
    if (expected && file.id() != *expected) reject();
    const size_t length = file.size();
    if (length < 10 || length > limit) reject();
    std::vector<uint8_t> bytes(length);
    size_t done = 0;
    while (done < length) {
        const auto n = file.read(bytes.data() + done, length - done);
        if (n == 0) reject();
        done += n;
    }
    uint8_t extra = 0;
    if (file.read(&extra, 1)) reject();
    return bytes;
}

// Stage in the destination directory and publish only the complete file.
// Never truncate an existing path. A first save is always exclusive. The
// application supplies trusted directories, just as for explicit reads.
void publish(LastExport& next, const LastExport& previous) {
    const auto& path = next.path;
    const auto& bytes = next.bytes;
    const bool update = previous.path == path;
    const auto stage = ".unsynapsed-" + std::to_string(Clock::now().time_since_epoch().count()) + ".tmp";
#ifdef _WIN32
    const auto name = local_name(path, true);
    const auto pending = local_name(path.parent_path() / stage, true);
    const HANDLE file = CreateFileW(pending.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW,
                                    FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
    if (file == INVALID_HANDLE_VALUE) reject();
    struct Cleanup {
        const wchar_t* path;
        ~Cleanup() { if (path) DeleteFileW(path); }
    } cleanup{pending.c_str()};
    DWORD n = 0;
    const bool written = WriteFile(file, bytes.data(), static_cast<DWORD>(bytes.size()), &n, nullptr)
        && n == bytes.size() && FlushFileBuffers(file);
    try {
        if (!written) reject();
        next.id = identity(file);
    } catch (...) {
        CloseHandle(file);
        throw;
    }
    if (!CloseHandle(file)) reject();
    if (update && read_bytes(path, &previous.id) != previous.bytes) reject();
    if (!MoveFileExW(pending.c_str(), name.c_str(),
                     MOVEFILE_WRITE_THROUGH | (update ? MOVEFILE_REPLACE_EXISTING : 0))) reject();
    cleanup.path = nullptr;
#else
    Descriptor parent;
    const int dir = parent.directory(path);
    const auto name = path.filename();
    Descriptor file;
    file.fd = ::openat(dir, stage.c_str(), O_WRONLY | O_CREAT | O_CLOEXEC | O_NOFOLLOW | O_EXCL, 0600);
    if (file.fd < 0) reject();
    struct Cleanup {
        int dir;
        const char* name;
        ~Cleanup() { if (name) ::unlinkat(dir, name, 0); }
    } cleanup{dir, stage.c_str()};
    size_t done = 0;
    while (done < bytes.size()) {
        const auto n = ::write(file.fd, bytes.data() + done, bytes.size() - done);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) reject();
        done += static_cast<size_t>(n);
    }
    next.id = identity(file.fd);
    if (::fsync(file.fd) || ::close(std::exchange(file.fd, -1))) reject();
    if (update) {
        if (read_bytes(path, &previous.id) != previous.bytes || ::renameat(dir, stage.c_str(), dir, name.c_str())) reject();
        cleanup.name = nullptr;
    } else if (::linkat(dir, stage.c_str(), dir, name.c_str(), 0)) {
        reject();
    }
#endif
}

} // namespace

std::vector<uint8_t> read_animation_file(Text path) {
    return read_bytes(file_path(path));
}

std::vector<uint8_t> read_editor_file(Text path, uint32_t supported) {
    auto bytes = read_bytes(file_path(path), nullptr, max_editor_bytes);
    validate_editor_file(bytes, supported);
    return bytes;
}

void Export::capture(Clip& clip) {
    bytes = clip.export_bytes();
    if (!clip.output) clip.output = std::make_shared<LastExport>();
    owner = clip.output;
}

void Export::write(Text name) {
    auto path = file_path(name);
    if (!path.is_absolute() && path.has_root_path()) reject();
    LastExport next{{}, fs::absolute(path).lexically_normal(), std::move(bytes)};
    publish(next, *owner);
    *owner = std::move(next);
}

} // namespace chroma
