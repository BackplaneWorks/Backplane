#pragma once

#include <string>

struct SDL_Window;

namespace sexcrandr {

struct MacWindowChrome {
    float stripHeight = 0.0f;  // Total height (pt) of the top darker bar containing traffic lights & pills
    float centerY = 0.0f;      // Exact vertical center (pt from top) of native traffic lights
    float leftInset = 0.0f;    // Left margin (pt) clearing the green zoom button
};

// Configure a full-bleed dark macOS NSWindow keeping native traffic lights and returning their live layout.
MacWindowChrome configureStyledWindow(SDL_Window* window);

bool macCopyPng(const void* bytes, std::size_t size);

// Show a native macOS NSSavePanel for exporting a PNG. Returns empty string if cancelled.
std::string macSavePngDialog(SDL_Window* window, const std::string& defaultFilename,
                             const std::string& title = "Export Studio PNG");

} // namespace sexcrandr
