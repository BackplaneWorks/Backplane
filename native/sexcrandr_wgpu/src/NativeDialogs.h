#pragma once

#include <cstdint>
#include <vector>
#include <filesystem>
#include <optional>
#include <string>

struct SDL_Window;

namespace sexcrandr::wgpu_app {

// Publish a rendered PNG as an image, without creating an export file.
bool copyPng(SDL_Window* window, const std::vector<uint8_t>& png);

// Open a native OS Save File dialog filtered to PNG images.
// Returns the chosen file path (guaranteed .png suffix), or std::nullopt if the user cancelled.
std::optional<std::filesystem::path> savePngDialog(SDL_Window* window,
                                                   const std::string& defaultFilename,
                                                   const std::string& title = "Export Studio PNG");

} // namespace sexcrandr::wgpu_app
