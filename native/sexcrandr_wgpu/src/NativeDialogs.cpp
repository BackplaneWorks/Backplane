#include "NativeDialogs.h"

#include <algorithm>
#include <cctype>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#if defined(__APPLE__)
#include "MacWindowStyle.h"
#elif defined(_WIN32)
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <commdlg.h>
#include <stb_image.h>
#include <SDL.h>
#include <SDL_syswm.h>
#else
#include <cerrno>
#include <fcntl.h>
#include <spawn.h>
#include <sys/mman.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>
#endif

namespace sexcrandr::wgpu_app {

namespace {

std::filesystem::path ensurePngExtension(std::filesystem::path p) {
    std::string ext = p.extension().string();
    for (char& c : ext) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    if (ext != ".png") {
        p += ".png";
    }
    return p;
}

#if !defined(__APPLE__) && !defined(_WIN32)
// Run an external dialog helper without a shell. Returns exit status (127 if executable not found).
int runDialogTool(const std::vector<std::string>& argv, std::string& outStdout) {
    int pipefd[2];
    if (pipe(pipefd) != 0) return -1;

    pid_t pid = fork();
    if (pid < 0) {
        close(pipefd[0]);
        close(pipefd[1]);
        return -1;
    }
    if (pid == 0) {
        close(pipefd[0]);
        dup2(pipefd[1], STDOUT_FILENO);
        close(pipefd[1]);
        std::vector<char*> cargs;
        cargs.reserve(argv.size() + 1);
        for (const auto& s : argv) cargs.push_back(const_cast<char*>(s.c_str()));
        cargs.push_back(nullptr);
        execvp(cargs[0], cargs.data());
        _exit(127);
    }

    close(pipefd[1]);
    outStdout.clear();
    char buf[512];
    ssize_t n = 0;
    while ((n = read(pipefd[0], buf, sizeof(buf))) > 0) {
        outStdout.append(buf, static_cast<size_t>(n));
    }
    close(pipefd[0]);

    int status = 0;
    if (waitpid(pid, &status, 0) < 0) return -1;
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    return -1;
}

std::string trimNewlines(std::string s) {
    while (!s.empty() && (s.back() == '\n' || s.back() == '\r')) s.pop_back();
    return s;
}
#endif

} // namespace

bool copyPng(SDL_Window* window, const std::vector<uint8_t>& png) {
    if (png.empty()) return false;
#if defined(__APPLE__)
    (void)window;
    return sexcrandr::macCopyPng(png.data(), png.size());
#elif defined(_WIN32)
    SDL_SysWMinfo info;
    SDL_VERSION(&info.version);
    if (!window || !SDL_GetWindowWMInfo(window, &info) || info.subsystem != SDL_SYSWM_WINDOWS)
        return false;
    const UINT format = RegisterClipboardFormatW(L"PNG");
    if (!format || !OpenClipboard(info.info.win.window)) return false;
    auto publish = [](UINT type, const void* data, size_t length) {
        HGLOBAL block = GlobalAlloc(GMEM_MOVEABLE, length);
        if (!block) return false;
        if (void* dst = GlobalLock(block)) {
            std::memcpy(dst, data, length);
            GlobalUnlock(block);
            if (SetClipboardData(type, block)) return true; // ownership transferred
        }
        GlobalFree(block);
        return false;
    };
    bool ok = EmptyClipboard() && publish(format, png.data(), png.size());
    // Older Windows programs only request a device-independent bitmap.
    int w, h;
    if (ok) {
        if (auto* pixels = stbi_load_from_memory(png.data(), static_cast<int>(png.size()), &w, &h, nullptr, 4)) {
            BITMAPV5HEADER header{};
            header.bV5Size = sizeof(header);
            header.bV5Width = w;
            header.bV5Height = -h;
            header.bV5Planes = 1;
            header.bV5BitCount = 32;
            header.bV5Compression = BI_BITFIELDS;
            header.bV5RedMask = 0x00ff0000;
            header.bV5GreenMask = 0x0000ff00;
            header.bV5BlueMask = 0x000000ff;
            header.bV5AlphaMask = 0xff000000;
            header.bV5CSType = LCS_sRGB;
            const size_t size = static_cast<size_t>(w) * h * 4;
            for (size_t i = 0; i < size; i += 4) std::swap(pixels[i], pixels[i + 2]);
            std::vector<uint8_t> dib(sizeof(header) + size);
            std::memcpy(dib.data(), &header, sizeof(header));
            std::memcpy(dib.data() + sizeof(header), pixels, size);
            stbi_image_free(pixels);
            publish(CF_DIBV5, dib.data(), dib.size());
        }
    }
    CloseClipboard();
    return ok;
#else
    (void)window;
    // A seekable anonymous input avoids SIGPIPE if a clipboard helper exits
    // early and lets us retry via XWayland. The helper owns the selection.
    const int fd = memfd_create("studio-png", MFD_CLOEXEC);
    if (fd < 0) return false;
    size_t sent = 0;
    while (sent < png.size()) {
        const ssize_t n = write(fd, png.data() + sent, png.size() - sent);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) { close(fd); return false; }
        sent += static_cast<size_t>(n);
    }
    auto run = [fd](std::vector<std::string> args) {
        if (lseek(fd, 0, SEEK_SET) < 0) return false;
        std::vector<char*> argv;
        for (auto& arg : args) argv.push_back(arg.data());
        argv.push_back(nullptr);
        posix_spawn_file_actions_t actions;
        if (posix_spawn_file_actions_init(&actions)) return false;
        pid_t pid;
        const bool started = !posix_spawn_file_actions_adddup2(&actions, fd, STDIN_FILENO) &&
            !posix_spawn_file_actions_addopen(&actions, STDOUT_FILENO, "/dev/null", O_WRONLY, 0) &&
            !posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) &&
            !posix_spawnp(&pid, argv[0], &actions, nullptr, argv.data(), environ);
        posix_spawn_file_actions_destroy(&actions);
        if (!started) return false;
        int status;
        while (waitpid(pid, &status, 0) < 0) if (errno != EINTR) return false;
        return WIFEXITED(status) && WEXITSTATUS(status) == 0;
    };
    const bool ok = (std::getenv("WAYLAND_DISPLAY") && run({"wl-copy", "--type", "image/png"})) ||
        (std::getenv("DISPLAY") && run({"xclip", "-selection", "clipboard", "-in", "-target", "image/png"}));
    close(fd);
    return ok;
#endif
}

std::optional<std::filesystem::path> savePngDialog(SDL_Window* window,
                                                   const std::string& defaultFilename,
                                                   const std::string& title) {
    const std::string fallbackName = defaultFilename.empty() ? "studio_render.png" : defaultFilename;

#if defined(__APPLE__)
    std::string chosen = sexcrandr::macSavePngDialog(window, fallbackName, title);
    if (chosen.empty()) return std::nullopt;
    return ensurePngExtension(std::filesystem::path(chosen));

#elif defined(_WIN32)
    HWND owner = nullptr;
    if (window) {
        SDL_SysWMinfo wmi;
        SDL_VERSION(&wmi.version);
        if (SDL_GetWindowWMInfo(window, &wmi) && wmi.subsystem == SDL_SYSWM_WINDOWS) {
            owner = wmi.info.win.window;
        }
    }

    auto toWide = [](const std::string& utf8) -> std::wstring {
        if (utf8.empty()) return {};
        int len = MultiByteToWideChar(CP_UTF8, 0, utf8.c_str(), -1, nullptr, 0);
        if (len <= 0) return {};
        std::wstring w(static_cast<size_t>(len), L'\0');
        MultiByteToWideChar(CP_UTF8, 0, utf8.c_str(), -1, w.data(), len);
        if (!w.empty() && w.back() == L'\0') w.pop_back();
        return w;
    };

    wchar_t fileBuf[4096]{};
    std::wstring defW = toWide(fallbackName);
    if (defW.size() < std::size(fileBuf) - 1) {
        std::copy(defW.begin(), defW.end(), fileBuf);
    }
    std::wstring titleW = toWide(title);

    OPENFILENAMEW ofn{};
    ofn.lStructSize = sizeof(ofn);
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = L"PNG Image (*.png)\0*.png\0All Files (*.*)\0*.*\0";
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = fileBuf;
    ofn.nMaxFile = static_cast<DWORD>(std::size(fileBuf));
    ofn.lpstrDefExt = L"png";
    ofn.lpstrTitle = titleW.empty() ? L"Export Studio PNG" : titleW.c_str();
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

    if (!GetSaveFileNameW(&ofn)) {
        return std::nullopt;
    }
    return ensurePngExtension(std::filesystem::path(fileBuf));

#else
    (void)window;
    std::string out;
    // 1. Try GTK/GNOME native zenity
    int rc = runDialogTool(
        {"zenity", "--file-selection", "--save", "--confirm-overwrite",
         "--title=" + title, "--filename=" + fallbackName, "--file-filter=PNG images | *.png"},
        out);
    if (rc == 0) {
        out = trimNewlines(out);
        if (!out.empty()) return ensurePngExtension(std::filesystem::path(out));
        return std::nullopt;
    }
    if (rc != 127) {
        // zenity ran and user cancelled
        return std::nullopt;
    }

    // 2. Fallback to KDE kdialog
    rc = runDialogTool({"kdialog", "--getsavefilename", fallbackName, "*.png|PNG images", "--title", title}, out);
    if (rc == 0) {
        out = trimNewlines(out);
        if (!out.empty()) return ensurePngExtension(std::filesystem::path(out));
        return std::nullopt;
    }
    if (rc != 127) {
        return std::nullopt;
    }

    // 3. Headless / minimal Linux fallback when neither zenity nor kdialog is installed
    return ensurePngExtension(std::filesystem::current_path() / fallbackName);
#endif
}

} // namespace sexcrandr::wgpu_app
