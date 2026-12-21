#pragma once

#include <webgpu/webgpu.h>
#include <webgpu/wgpu.h>

#include <cstdint>
#include <filesystem>
#include <string>
#include <vector>

struct SDL_Window;

namespace sexcrandr::wgpu_app {

inline WGPUStringView wgpuStr(const char* s) {
    return WGPUStringView{s, s ? WGPU_STRLEN : 0};
}
inline WGPUStringView wgpuStr(const std::string& s) {
    return WGPUStringView{s.c_str(), s.size()};
}
// Forbid passing a temporary std::string to wgpuStr (prevents dangling WGPUStringView pointers).
WGPUStringView wgpuStr(std::string&&) = delete;

struct GpuTexture {
    WGPUTexture texture = nullptr;
    WGPUTextureView view = nullptr;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t mipLevels = 1;
    WGPUTextureFormat format = WGPUTextureFormat_RGBA8Unorm;

    void release() {
        if (view) { wgpuTextureViewRelease(view); view = nullptr; }
        if (texture) { wgpuTextureDestroy(texture); wgpuTextureRelease(texture); texture = nullptr; }
    }
};

class WgpuContext {
  public:
    ~WgpuContext() { shutdown(); }

    bool init(SDL_Window* window, int width, int height, bool headless);
    void resizeSurface(int width, int height);
    void shutdown();

    WGPUShaderModule createShaderModule(const std::string& wgslSource, const char* label = nullptr) const;
    WGPUShaderModule loadShaderFile(const std::filesystem::path& path) const;

    // Upload RGBA8 texture with full mipmap chain (box-filtered in linear space for sRGB textures).
    GpuTexture createTextureRGBA8(const uint8_t* rgba, uint32_t w, uint32_t h, bool srgb,
                                  bool genMips = true, const char* label = nullptr) const;
    GpuTexture loadPngTexture(const std::filesystem::path& path, bool srgb, bool genMips = true) const;
    // Load Radiance .hdr equirectangular panorama as RGBA16Float (fallback 1x1 black if missing).
    GpuTexture loadHdrTexture(const std::filesystem::path& path) const;
    GpuTexture createSolidTexture(uint8_t r, uint8_t g, uint8_t b, uint8_t a, bool srgb = false) const;

    GpuTexture createRenderTarget(uint32_t w, uint32_t h, WGPUTextureFormat fmt,
                                  WGPUTextureUsage extraUsage = 0, const char* label = nullptr) const;

    WGPUBuffer createBuffer(const void* data, size_t sizeBytes, WGPUBufferUsage usage,
                            const char* label = nullptr) const;

    // Synchronous GPU readback helpers (for headless PNG export & OIDN denoising)
    std::vector<uint8_t> readTextureRGBA8(WGPUTexture tex, uint32_t w, uint32_t h) const;
    std::vector<float> readTextureRGBA32F(WGPUTexture tex, uint32_t w, uint32_t h) const;

    // Optional Intel OIDN denoise on linear RGB32F beauty (+ optional albedo & normal AOVs).
    static bool denoiseOidn(std::vector<float>& beautyRgb, const std::vector<float>* albedoRgb,
                            const std::vector<float>* normalRgb, uint32_t w, uint32_t h);

    WGPUInstance instance = nullptr;
    WGPUAdapter adapter = nullptr;
    WGPUDevice device = nullptr;
    WGPUQueue queue = nullptr;
    WGPUSurface surface = nullptr;
    WGPUTextureFormat surfaceFormat = WGPUTextureFormat_BGRA8Unorm;
    uint32_t surfaceWidth = 0;
    uint32_t surfaceHeight = 0;
    std::string adapterName;
};

#ifdef __APPLE__
void* createMetalLayerForSDLWindow(SDL_Window* window);
#endif

} // namespace sexcrandr::wgpu_app
