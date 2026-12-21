#pragma once

#include <filesystem>
#include <optional>
#include <string>

struct SDL_Window;

namespace sexcrandr::wgpu_app {

// Open a native OS Save File dialog filtered to PNG images.
// Returns the chosen file path (guaranteed .png suffix), or std::nullopt if the user cancelled.
std::optional<std::filesystem::path> savePngDialog(SDL_Window* window,
                                                   const std::string& defaultFilename,
                                                   const std::string& title = "Export Studio PNG");

} // namespace sexcrandr::wgpu_app
