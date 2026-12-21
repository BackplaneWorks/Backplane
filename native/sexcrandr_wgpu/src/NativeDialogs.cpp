#include "NativeDialogs.h"

#include <algorithm>
#include <cctype>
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
#include <SDL.h>
#include <SDL_syswm.h>
#else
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
