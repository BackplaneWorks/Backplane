#define STB_IMAGE_IMPLEMENTATION
#include <stb_image.h>
#define STB_IMAGE_WRITE_IMPLEMENTATION
#include <stb_image_write.h>

#include "WgpuContext.h"

#ifdef SEXCRANDR_HAS_OIDN
#include <OpenImageDenoise/oidn.hpp>
#endif

#include <SDL.h>
#include <SDL_syswm.h>
#ifdef None
#undef None
#endif
#ifdef Success
#undef Success
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstring>
#include <fstream>
#include <iostream>
#include <sstream>
#include <stdexcept>

namespace sexcrandr::wgpu_app {

namespace {

inline float srgbByteToLin(uint8_t u) {
    float c = u / 255.0f;
    return c <= 0.04045f ? c / 12.92f : std::pow((c + 0.055f) / 1.055f, 2.4f);
}

inline uint8_t linToSrgbByte(float c) {
    c = std::clamp(c, 0.0f, 1.0f);
    float s = c <= 0.0031308f ? c * 12.92f : 1.055f * std::pow(c, 1.0f / 2.4f) - 0.055f;
    return static_cast<uint8_t>(std::clamp(std::lround(s * 255.0f), 0L, 255L));
}

// IEEE-754 float32 -> float16 conversion for RGBA16Float HDR uploads
uint16_t floatToHalf(float value) {
    uint32_t bits = 0;
    std::memcpy(&bits, &value, 4);
    uint32_t sign = (bits >> 16) & 0x8000u;
    int32_t exp = static_cast<int32_t>((bits >> 23) & 0xFFu) - 127 + 15;
    uint32_t mant = bits & 0x007FFFFFu;
    if (exp <= 0) {
        if (exp < -10) return static_cast<uint16_t>(sign);
        mant |= 0x00800000u;
        uint32_t shift = static_cast<uint32_t>(14 - exp);
        return static_cast<uint16_t>(sign | (mant >> shift));
    }
    if (exp >= 31) return static_cast<uint16_t>(sign | 0x7BFFu); // clamp finite max (65504)
    return static_cast<uint16_t>(sign | (static_cast<uint32_t>(exp) << 10) | (mant >> 13));
}

void onUncapturedError(WGPUDevice const*, WGPUErrorType type, WGPUStringView message, void*, void*) {
    std::cerr << "[wgpu ERROR type=" << static_cast<int>(type) << "] "
              << std::string_view(message.data ? message.data : "", message.length) << "\n";
}

void onDeviceLost(WGPUDevice const*, WGPUDeviceLostReason reason, WGPUStringView message, void*, void*) {
    if (reason != WGPUDeviceLostReason_Destroyed) {
        std::cerr << "[wgpu DEVICE LOST reason=" << static_cast<int>(reason) << "] "
                  << std::string_view(message.data ? message.data : "", message.length) << "\n";
    }
}

WGPUSurface createSurfaceFromSDL(WGPUInstance instance, SDL_Window* window) {
    if (!window) return nullptr;
#ifdef __APPLE__
    void* layer = createMetalLayerForSDLWindow(window);
    WGPUSurfaceSourceMetalLayer metalSrc{};
    metalSrc.chain.sType = WGPUSType_SurfaceSourceMetalLayer;
    metalSrc.layer = layer;
    WGPUSurfaceDescriptor desc{};
    desc.nextInChain = &metalSrc.chain;
    return wgpuInstanceCreateSurface(instance, &desc);
#else
    SDL_SysWMinfo wm{};
    SDL_VERSION(&wm.version);
    if (!SDL_GetWindowWMInfo(window, &wm)) {
        throw std::runtime_error(std::string("SDL_GetWindowWMInfo failed: ") + SDL_GetError());
    }
#ifdef _WIN32
    WGPUSurfaceSourceWindowsHWND winSrc{};
    winSrc.chain.sType = WGPUSType_SurfaceSourceWindowsHWND;
    winSrc.hinstance = wm.info.win.hinstance;
    winSrc.hwnd = wm.info.win.window;
    WGPUSurfaceDescriptor desc{};
    desc.nextInChain = &winSrc.chain;
    return wgpuInstanceCreateSurface(instance, &desc);
#else
    if (wm.subsystem == SDL_SYSWM_WAYLAND) {
        WGPUSurfaceSourceWaylandSurface wlSrc{};
        wlSrc.chain.sType = WGPUSType_SurfaceSourceWaylandSurface;
        wlSrc.display = wm.info.wl.display;
        wlSrc.surface = wm.info.wl.surface;
        WGPUSurfaceDescriptor desc{};
        desc.nextInChain = &wlSrc.chain;
        return wgpuInstanceCreateSurface(instance, &desc);
    }
    WGPUSurfaceSourceXlibWindow x11Src{};
    x11Src.chain.sType = WGPUSType_SurfaceSourceXlibWindow;
    x11Src.display = wm.info.x11.display;
    x11Src.window = static_cast<uint64_t>(wm.info.x11.window);
    WGPUSurfaceDescriptor desc{};
    desc.nextInChain = &x11Src.chain;
    return wgpuInstanceCreateSurface(instance, &desc);
#endif
#endif
}

} // namespace

bool WgpuContext::init(SDL_Window* window, int width, int height, bool headless) {
    WGPUInstanceDescriptor instDesc{};
    instance = wgpuCreateInstance(&instDesc);
    if (!instance) return false;

    if (!headless && window) {
        surface = createSurfaceFromSDL(instance, window);
    }

    struct AdapterWait {
        WGPUAdapter adapter = nullptr;
        bool done = false;
    } aw;

    auto requestAdapter = [&](bool forceFallback) -> WGPUAdapter {
        AdapterWait aw;
        WGPURequestAdapterOptions opts{};
        opts.powerPreference = WGPUPowerPreference_HighPerformance;
        opts.compatibleSurface = surface;
        opts.forceFallbackAdapter = forceFallback;
#ifdef __linux__
        // Sexcrandr's WGSL shaders use textureLoad on depth textures, which wgpu's
        // OpenGL/GLSL backend rejects; always target Vulkan (hardware or lavapipe).
        opts.backendType = WGPUBackendType_Vulkan;
#endif
        WGPURequestAdapterCallbackInfo acb{};
        acb.mode = WGPUCallbackMode_AllowSpontaneous;
        acb.callback = [](WGPURequestAdapterStatus status, WGPUAdapter ad, WGPUStringView msg, void* ud1, void*) {
            auto* w = static_cast<AdapterWait*>(ud1);
            if (status == WGPURequestAdapterStatus_Success) {
                w->adapter = ad;
            } else {
                std::cerr << "[wgpu] Adapter request failed: "
                          << std::string_view(msg.data ? msg.data : "", msg.length) << "\n";
            }
            w->done = true;
        };
        acb.userdata1 = &aw;
        wgpuInstanceRequestAdapter(instance, &opts, acb);
        while (!aw.done) wgpuInstanceProcessEvents(instance);
        return aw.adapter;
    };

    const char* swEnv = std::getenv("SEXCRANDR_SOFTWARE");
    bool wantSoftware = swEnv && swEnv[0] != '\0' && std::string_view(swEnv) != "0";
    adapter = requestAdapter(wantSoftware);
    if (!adapter && !wantSoftware) {
        adapter = requestAdapter(true);
    }
    if (!adapter) return false;

    WGPUAdapterInfo info{};
    if (wgpuAdapterGetInfo(adapter, &info) == WGPUStatus_Success) {
        if (info.device.data) adapterName.assign(info.device.data, info.device.length);
        std::cout << "[sexcrandr_wgpu] Adapter: " << adapterName << "\n";
        wgpuAdapterInfoFreeMembers(info);
    }

    WGPULimits supportedLimits{};
    wgpuAdapterGetLimits(adapter, &supportedLimits);

    WGPULimits reqLimits = supportedLimits;
    // Request generous limits supported by this GPU (5+ MRT G-buffer, large BVH storage buffers)
    reqLimits.maxColorAttachments = std::min<uint32_t>(supportedLimits.maxColorAttachments, 8);
    reqLimits.maxStorageBuffersPerShaderStage = std::min<uint32_t>(supportedLimits.maxStorageBuffersPerShaderStage, 8);
    reqLimits.maxSampledTexturesPerShaderStage = std::min<uint32_t>(supportedLimits.maxSampledTexturesPerShaderStage, 16);

    // Optional native features (e.g., Float32Filterable if supported)
    std::vector<WGPUFeatureName> features;
    if (wgpuAdapterHasFeature(adapter, WGPUFeatureName_Float32Filterable)) {
        features.push_back(WGPUFeatureName_Float32Filterable);
    }

    struct DeviceWait {
        WGPUDevice device = nullptr;
        bool done = false;
    } dw;

    WGPUDeviceDescriptor devDesc{};
    devDesc.label = wgpuStr("sexcrandr_wgpu_device");
    devDesc.requiredFeatureCount = features.size();
    devDesc.requiredFeatures = features.empty() ? nullptr : features.data();
    devDesc.requiredLimits = &reqLimits;
    devDesc.deviceLostCallbackInfo.mode = WGPUCallbackMode_AllowSpontaneous;
    devDesc.deviceLostCallbackInfo.callback = onDeviceLost;
    devDesc.uncapturedErrorCallbackInfo.callback = onUncapturedError;

    WGPURequestDeviceCallbackInfo dcb{};
    dcb.mode = WGPUCallbackMode_AllowSpontaneous;
    dcb.callback = [](WGPURequestDeviceStatus status, WGPUDevice dev, WGPUStringView msg, void* ud1, void*) {
        auto* w = static_cast<DeviceWait*>(ud1);
        if (status == WGPURequestDeviceStatus_Success) {
            w->device = dev;
        } else {
            std::cerr << "[wgpu] Device request failed: "
                      << std::string_view(msg.data ? msg.data : "", msg.length) << "\n";
        }
        w->done = true;
    };
    dcb.userdata1 = &dw;
    wgpuAdapterRequestDevice(adapter, &devDesc, dcb);
    while (!dw.done) wgpuInstanceProcessEvents(instance);
    device = dw.device;
    if (!device) return false;

    queue = wgpuDeviceGetQueue(device);

    if (surface) {
        WGPUSurfaceCapabilities caps{};
        wgpuSurfaceGetCapabilities(surface, adapter, &caps);
        surfaceFormat = WGPUTextureFormat_BGRA8Unorm;
        for (size_t i = 0; i < caps.formatCount; ++i) {
            if (caps.formats[i] == WGPUTextureFormat_BGRA8Unorm || caps.formats[i] == WGPUTextureFormat_RGBA8Unorm) {
                surfaceFormat = caps.formats[i];
                break;
            }
        }
        wgpuSurfaceCapabilitiesFreeMembers(caps);
        resizeSurface(width, height);
    }
    return true;
}

void WgpuContext::resizeSurface(int width, int height) {
    if (!surface || width <= 0 || height <= 0) return;
    surfaceWidth = static_cast<uint32_t>(width);
    surfaceHeight = static_cast<uint32_t>(height);
    WGPUSurfaceConfiguration cfg{};
    cfg.device = device;
    cfg.format = surfaceFormat;
    cfg.usage = WGPUTextureUsage_RenderAttachment;
    cfg.width = surfaceWidth;
    cfg.height = surfaceHeight;
    cfg.presentMode = WGPUPresentMode_Fifo;
    cfg.alphaMode = WGPUCompositeAlphaMode_Auto;
    wgpuSurfaceConfigure(surface, &cfg);
}

void WgpuContext::shutdown() {
    if (surface) { wgpuSurfaceUnconfigure(surface); wgpuSurfaceRelease(surface); surface = nullptr; }
    if (queue) { wgpuQueueRelease(queue); queue = nullptr; }
    if (device) { wgpuDeviceRelease(device); device = nullptr; }
    if (adapter) { wgpuAdapterRelease(adapter); adapter = nullptr; }
    if (instance) { wgpuInstanceRelease(instance); instance = nullptr; }
}

WGPUShaderModule WgpuContext::createShaderModule(const std::string& wgslSource, const char* label) const {
    WGPUShaderSourceWGSL wgsl{};
    wgsl.chain.sType = WGPUSType_ShaderSourceWGSL;
    wgsl.code = wgpuStr(wgslSource);
    WGPUShaderModuleDescriptor desc{};
    desc.nextInChain = &wgsl.chain;
    desc.label = wgpuStr(label);
    return wgpuDeviceCreateShaderModule(device, &desc);
}

WGPUShaderModule WgpuContext::loadShaderFile(const std::filesystem::path& path) const {
    std::ifstream f(path);
    if (!f) throw std::runtime_error("Cannot open WGSL shader: " + path.string());
    std::ostringstream ss;
    ss << f.rdbuf();
    return createShaderModule(ss.str(), path.filename().string().c_str());
}

GpuTexture WgpuContext::createTextureRGBA8(const uint8_t* rgba, uint32_t w, uint32_t h, bool srgb,
                                           bool genMips, const char* label) const {
    GpuTexture out;
    out.width = std::max(1u, w);
    out.height = std::max(1u, h);
    out.mipLevels = genMips ? (static_cast<uint32_t>(std::floor(std::log2(std::max(out.width, out.height)))) + 1u) : 1u;
    out.format = srgb ? WGPUTextureFormat_RGBA8UnormSrgb : WGPUTextureFormat_RGBA8Unorm;

    WGPUTextureDescriptor td{};
    td.label = wgpuStr(label);
    td.dimension = WGPUTextureDimension_2D;
    td.size = {out.width, out.height, 1};
    td.mipLevelCount = out.mipLevels;
    td.sampleCount = 1;
    td.format = out.format;
    td.usage = WGPUTextureUsage_TextureBinding | WGPUTextureUsage_CopyDst;
    out.texture = wgpuDeviceCreateTexture(device, &td);

    // Encode the 2x2 box average in linear light. Avoid 15 pow calls per
    // output texel on large sRGB atlases. Quantize only at the final lookup.
    static const auto decode = [] {
        std::array<float, 256> lut{};
        for (size_t i = 0; i < lut.size(); ++i) lut[i] = srgbByteToLin(i);
        return lut;
    }();
    static const auto encode = [] {
        std::array<uint8_t, 65536> lut{};
        for (size_t i = 0; i < lut.size(); ++i) lut[i] = linToSrgbByte(i / 65535.0f);
        return lut;
    }();
    std::vector<uint8_t> mipPixels;
    const uint8_t* cur = rgba;
    uint32_t cw = out.width, ch = out.height;
    for (uint32_t mip = 0; mip < out.mipLevels; ++mip) {
        WGPUTexelCopyTextureInfo dst{};
        dst.texture = out.texture;
        dst.mipLevel = mip;
        dst.aspect = WGPUTextureAspect_All;
        WGPUTexelCopyBufferLayout layout{};
        layout.bytesPerRow = cw * 4;
        layout.rowsPerImage = ch;
        WGPUExtent3D ext{cw, ch, 1};
        wgpuQueueWriteTexture(queue, &dst, cur, size_t(cw) * ch * 4, &layout, &ext);

        if (mip + 1 < out.mipLevels) {
            uint32_t nw = std::max(1u, cw / 2);
            uint32_t nh = std::max(1u, ch / 2);
            std::vector<uint8_t> next(static_cast<size_t>(nw) * nh * 4);
            for (uint32_t y = 0; y < nh; ++y) {
                for (uint32_t x = 0; x < nw; ++x) {
                    uint32_t sx0 = std::min(cw - 1, x * 2);
                    uint32_t sx1 = std::min(cw - 1, x * 2 + 1);
                    uint32_t sy0 = std::min(ch - 1, y * 2);
                    uint32_t sy1 = std::min(ch - 1, y * 2 + 1);
                    const uint8_t* p00 = &cur[(sy0 * cw + sx0) * 4];
                    const uint8_t* p10 = &cur[(sy0 * cw + sx1) * 4];
                    const uint8_t* p01 = &cur[(sy1 * cw + sx0) * 4];
                    const uint8_t* p11 = &cur[(sy1 * cw + sx1) * 4];
                    uint8_t* d = &next[(y * nw + x) * 4];
                    if (srgb) {
                        for (int c = 0; c < 3; ++c) {
                            float avg = 0.25f * (decode[p00[c]] + decode[p10[c]] +
                                                 decode[p01[c]] + decode[p11[c]]);
                            d[c] = encode[static_cast<unsigned>(avg * 65535.0f + 0.5f)];
                        }
                        d[3] = static_cast<uint8_t>((int(p00[3]) + p10[3] + p01[3] + p11[3] + 2) >> 2);
                    } else {
                        for (int c = 0; c < 4; ++c) {
                            d[c] = static_cast<uint8_t>((int(p00[c]) + p10[c] + p01[c] + p11[c] + 2) >> 2);
                        }
                    }
                }
            }
            mipPixels.swap(next);
            cur = mipPixels.data();
            cw = nw; ch = nh;
        }
    }

    WGPUTextureViewDescriptor tvd{};
    tvd.format = out.format;
    tvd.dimension = WGPUTextureViewDimension_2D;
    tvd.baseMipLevel = 0;
    tvd.mipLevelCount = out.mipLevels;
    tvd.baseArrayLayer = 0;
    tvd.arrayLayerCount = 1;
    tvd.aspect = WGPUTextureAspect_All;
    out.view = wgpuTextureCreateView(out.texture, &tvd);
    return out;
}

GpuTexture WgpuContext::loadPngTexture(const std::filesystem::path& path, bool srgb, bool genMips) const {
    if (!std::filesystem::is_regular_file(path)) {
        return createSolidTexture(255, 255, 255, 255, srgb);
    }
    int w = 0, h = 0, ch = 0;
    stbi_uc* pixels = stbi_load(path.string().c_str(), &w, &h, &ch, 4);
    if (!pixels) {
        return createSolidTexture(255, 255, 255, 255, srgb);
    }
    GpuTexture t = createTextureRGBA8(pixels, static_cast<uint32_t>(w), static_cast<uint32_t>(h),
                                      srgb, genMips, path.filename().string().c_str());
    stbi_image_free(pixels);
    return t;
}

GpuTexture WgpuContext::loadHdrTexture(const std::filesystem::path& path) const {
    GpuTexture out;
    int w = 0, h = 0, ch = 0;
    float* data = std::filesystem::is_regular_file(path) ? stbi_loadf(path.string().c_str(), &w, &h, &ch, 4) : nullptr;
    if (!data || w <= 0 || h <= 0) {
        if (data) stbi_image_free(data);
        out.width = 1; out.height = 1; out.mipLevels = 1;
        out.format = WGPUTextureFormat_RGBA16Float;
        WGPUTextureDescriptor td{};
        td.dimension = WGPUTextureDimension_2D;
        td.size = {1, 1, 1};
        td.mipLevelCount = 1;
        td.sampleCount = 1;
        td.format = out.format;
        td.usage = WGPUTextureUsage_TextureBinding | WGPUTextureUsage_CopyDst;
        out.texture = wgpuDeviceCreateTexture(device, &td);
        uint16_t zero[4] = {0, 0, 0, floatToHalf(1.0f)};
        WGPUTexelCopyTextureInfo dst{}; dst.texture = out.texture; dst.aspect = WGPUTextureAspect_All;
        WGPUTexelCopyBufferLayout layout{}; layout.bytesPerRow = 8; layout.rowsPerImage = 1;
        WGPUExtent3D ext{1, 1, 1};
        wgpuQueueWriteTexture(queue, &dst, zero, sizeof(zero), &layout, &ext);
        out.view = wgpuTextureCreateView(out.texture, nullptr);
        return out;
    }

    out.width = static_cast<uint32_t>(w);
    out.height = static_cast<uint32_t>(h);
    out.mipLevels = static_cast<uint32_t>(std::floor(std::log2(std::max(out.width, out.height)))) + 1u;
    out.format = WGPUTextureFormat_RGBA16Float;

    const std::string hdrLabel = path.filename().string();
    WGPUTextureDescriptor td{};
    td.label = wgpuStr(hdrLabel);
    td.dimension = WGPUTextureDimension_2D;
    td.size = {out.width, out.height, 1};
    td.mipLevelCount = out.mipLevels;
    td.sampleCount = 1;
    td.format = out.format;
    td.usage = WGPUTextureUsage_TextureBinding | WGPUTextureUsage_CopyDst;
    out.texture = wgpuDeviceCreateTexture(device, &td);

    std::vector<float> cur(data, data + static_cast<size_t>(w) * h * 4);
    stbi_image_free(data);
    uint32_t cw = out.width, chH = out.height;
    for (uint32_t mip = 0; mip < out.mipLevels; ++mip) {
        std::vector<uint16_t> halfBuf(cur.size());
        for (size_t i = 0; i < cur.size(); ++i) halfBuf[i] = floatToHalf(cur[i]);
        WGPUTexelCopyTextureInfo dst{}; dst.texture = out.texture; dst.mipLevel = mip; dst.aspect = WGPUTextureAspect_All;
        WGPUTexelCopyBufferLayout layout{}; layout.bytesPerRow = cw * 8; layout.rowsPerImage = chH;
        WGPUExtent3D ext{cw, chH, 1};
        wgpuQueueWriteTexture(queue, &dst, halfBuf.data(), halfBuf.size() * 2, &layout, &ext);
        if (mip + 1 < out.mipLevels) {
            uint32_t nw = std::max(1u, cw / 2);
            uint32_t nh = std::max(1u, chH / 2);
            std::vector<float> next(static_cast<size_t>(nw) * nh * 4);
            for (uint32_t y = 0; y < nh; ++y) {
                for (uint32_t x = 0; x < nw; ++x) {
                    uint32_t sx0 = std::min(cw - 1, x * 2), sx1 = std::min(cw - 1, x * 2 + 1);
                    uint32_t sy0 = std::min(chH - 1, y * 2), sy1 = std::min(chH - 1, y * 2 + 1);
                    const float* p00 = &cur[(sy0 * cw + sx0) * 4];
                    const float* p10 = &cur[(sy0 * cw + sx1) * 4];
                    const float* p01 = &cur[(sy1 * cw + sx0) * 4];
                    const float* p11 = &cur[(sy1 * cw + sx1) * 4];
                    float* d = &next[(y * nw + x) * 4];
                    for (int c = 0; c < 4; ++c) d[c] = 0.25f * (p00[c] + p10[c] + p01[c] + p11[c]);
                }
            }
            cur.swap(next);
            cw = nw; chH = nh;
        }
    }
    out.view = wgpuTextureCreateView(out.texture, nullptr);
    return out;
}

GpuTexture WgpuContext::createSolidTexture(uint8_t r, uint8_t g, uint8_t b, uint8_t a, bool srgb) const {
    uint8_t px[4] = {r, g, b, a};
    return createTextureRGBA8(px, 1, 1, srgb, false, "solid");
}

GpuTexture WgpuContext::createRenderTarget(uint32_t w, uint32_t h, WGPUTextureFormat fmt,
                                           WGPUTextureUsage extraUsage, const char* label) const {
    GpuTexture out;
    out.width = std::max(1u, w);
    out.height = std::max(1u, h);
    out.mipLevels = 1;
    out.format = fmt;
    WGPUTextureDescriptor td{};
    td.label = wgpuStr(label);
    td.dimension = WGPUTextureDimension_2D;
    td.size = {out.width, out.height, 1};
    td.mipLevelCount = 1;
    td.sampleCount = 1;
    td.format = fmt;
    td.usage = WGPUTextureUsage_RenderAttachment | WGPUTextureUsage_TextureBinding | extraUsage;
    out.texture = wgpuDeviceCreateTexture(device, &td);
    out.view = wgpuTextureCreateView(out.texture, nullptr);
    return out;
}

WGPUBuffer WgpuContext::createBuffer(const void* data, size_t sizeBytes, WGPUBufferUsage usage,
                                     const char* label) const {
    size_t aligned = (std::max<size_t>(sizeBytes, 16) + 15) & ~size_t(15);
    WGPUBufferDescriptor bd{};
    bd.label = wgpuStr(label);
    bd.size = aligned;
    bd.usage = usage | (data ? WGPUBufferUsage_CopyDst : 0);
    WGPUBuffer buf = wgpuDeviceCreateBuffer(device, &bd);
    if (data && sizeBytes > 0) {
        if ((sizeBytes & 3) == 0) {
            wgpuQueueWriteBuffer(queue, buf, 0, data, sizeBytes);
        } else {
            std::vector<uint8_t> tmp(aligned, 0);
            std::memcpy(tmp.data(), data, sizeBytes);
            wgpuQueueWriteBuffer(queue, buf, 0, tmp.data(), aligned);
        }
    }
    return buf;
}

std::vector<uint8_t> WgpuContext::readTextureRGBA8(WGPUTexture tex, uint32_t w, uint32_t h) const {
    const uint32_t bytesPerRow = ((w * 4) + 255u) & ~255u;
    const size_t totalBytes = static_cast<size_t>(bytesPerRow) * h;

    WGPUBufferDescriptor bd{};
    bd.size = totalBytes;
    bd.usage = WGPUBufferUsage_CopyDst | WGPUBufferUsage_MapRead;
    WGPUBuffer staging = wgpuDeviceCreateBuffer(device, &bd);

    WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(device, nullptr);
    WGPUTexelCopyTextureInfo src{}; src.texture = tex; src.aspect = WGPUTextureAspect_All;
    WGPUTexelCopyBufferInfo dst{}; dst.buffer = staging; dst.layout.bytesPerRow = bytesPerRow; dst.layout.rowsPerImage = h;
    WGPUExtent3D ext{w, h, 1};
    wgpuCommandEncoderCopyTextureToBuffer(enc, &src, &dst, &ext);
    WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, nullptr);
    wgpuQueueSubmit(queue, 1, &cb);
    wgpuCommandBufferRelease(cb);
    wgpuCommandEncoderRelease(enc);

    struct MapWait { bool done = false; WGPUMapAsyncStatus status = WGPUMapAsyncStatus_Error; } mw;
    WGPUBufferMapCallbackInfo mcb{};
    mcb.mode = WGPUCallbackMode_AllowSpontaneous;
    mcb.callback = [](WGPUMapAsyncStatus st, WGPUStringView, void* ud1, void*) {
        auto* m = static_cast<MapWait*>(ud1);
        m->status = st;
        m->done = true;
    };
    mcb.userdata1 = &mw;
    wgpuBufferMapAsync(staging, WGPUMapMode_Read, 0, totalBytes, mcb);
    while (!mw.done) wgpuDevicePoll(device, true, nullptr);

    std::vector<uint8_t> out(static_cast<size_t>(w) * h * 4);
    if (mw.status == WGPUMapAsyncStatus_Success) {
        const auto* mapped = static_cast<const uint8_t*>(wgpuBufferGetConstMappedRange(staging, 0, totalBytes));
        for (uint32_t y = 0; y < h; ++y) {
            std::memcpy(&out[static_cast<size_t>(y) * w * 4], &mapped[static_cast<size_t>(y) * bytesPerRow], w * 4);
        }
        wgpuBufferUnmap(staging);
    }
    wgpuBufferRelease(staging);
    return out;
}

std::vector<float> WgpuContext::readTextureRGBA32F(WGPUTexture tex, uint32_t w, uint32_t h) const {
    const uint32_t bytesPerRow = ((w * 16) + 255u) & ~255u;
    const size_t totalBytes = static_cast<size_t>(bytesPerRow) * h;

    WGPUBufferDescriptor bd{};
    bd.size = totalBytes;
    bd.usage = WGPUBufferUsage_CopyDst | WGPUBufferUsage_MapRead;
    WGPUBuffer staging = wgpuDeviceCreateBuffer(device, &bd);

    WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(device, nullptr);
    WGPUTexelCopyTextureInfo src{}; src.texture = tex; src.aspect = WGPUTextureAspect_All;
    WGPUTexelCopyBufferInfo dst{}; dst.buffer = staging; dst.layout.bytesPerRow = bytesPerRow; dst.layout.rowsPerImage = h;
    WGPUExtent3D ext{w, h, 1};
    wgpuCommandEncoderCopyTextureToBuffer(enc, &src, &dst, &ext);
    WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, nullptr);
    wgpuQueueSubmit(queue, 1, &cb);
    wgpuCommandBufferRelease(cb);
    wgpuCommandEncoderRelease(enc);

    struct MapWait { bool done = false; WGPUMapAsyncStatus status = WGPUMapAsyncStatus_Error; } mw;
    WGPUBufferMapCallbackInfo mcb{};
    mcb.mode = WGPUCallbackMode_AllowSpontaneous;
    mcb.callback = [](WGPUMapAsyncStatus st, WGPUStringView, void* ud1, void*) {
        auto* m = static_cast<MapWait*>(ud1);
        m->status = st;
        m->done = true;
    };
    mcb.userdata1 = &mw;
    wgpuBufferMapAsync(staging, WGPUMapMode_Read, 0, totalBytes, mcb);
    while (!mw.done) wgpuDevicePoll(device, true, nullptr);

    std::vector<float> out;
    if (mw.status == WGPUMapAsyncStatus_Success) {
        out.resize(static_cast<size_t>(w) * h * 4);
        const auto* mapped = static_cast<const uint8_t*>(wgpuBufferGetConstMappedRange(staging, 0, totalBytes));
        for (uint32_t y = 0; y < h; ++y) {
            std::memcpy(&out[static_cast<size_t>(y) * w * 4], &mapped[static_cast<size_t>(y) * bytesPerRow], w * 16);
        }
        wgpuBufferUnmap(staging);
    }
    wgpuBufferRelease(staging);
    return out;
}

// The bundled core keeps only rt_hdr_calb_cnrm and its small/large variants.
// Update scripts/trim-oidn-weights.py if RT, HDR, cleanAux, default quality
// or the caller's albedo and normal inputs change.
bool WgpuContext::denoiseOidn(std::vector<float>& beautyRgb, const std::vector<float>* albedoRgb,
                              const std::vector<float>* normalRgb, uint32_t w, uint32_t h) {
#ifdef SEXCRANDR_HAS_OIDN
#ifndef _WIN32
    setenv("HWLOC_HIDE_ERRORS", "2", 0);
#endif
    try {
        // Persist OIDN device, filter, and buffers across live viewport settles so repeat
        // Metal/CPU denoises skip kernel compilation (~60-150 ms on Apple Silicon).
        struct OidnCache {
            oidn::DeviceRef dev;
            oidn::FilterRef filter;
            oidn::BufferRef colorBuf, albBuf, nrmBuf, outBuf;
            uint32_t w = 0, h = 0;
            bool hasAlb = false, hasNrm = false;
        };
        static OidnCache cache;

        const bool wantAlb = albedoRgb && albedoRgb->size() == static_cast<size_t>(w) * h * 3;
        const bool wantNrm = normalRgb && normalRgb->size() == static_cast<size_t>(w) * h * 3;
        const size_t bytes = beautyRgb.size() * sizeof(float);

        if (!cache.dev) {
            cache.dev = oidn::newDevice(oidn::DeviceType::Default);
            cache.dev.commit();
        }
        if (!cache.filter || cache.w != w || cache.h != h || cache.hasAlb != wantAlb || cache.hasNrm != wantNrm) {
            cache.colorBuf = cache.dev.newBuffer(bytes);
            cache.outBuf = cache.dev.newBuffer(bytes);
            cache.albBuf = wantAlb ? cache.dev.newBuffer(bytes) : oidn::BufferRef();
            cache.nrmBuf = wantNrm ? cache.dev.newBuffer(bytes) : oidn::BufferRef();

            cache.filter = cache.dev.newFilter("RT");
            cache.filter.setImage("color", cache.colorBuf, oidn::Format::Float3, w, h);
            if (wantAlb) cache.filter.setImage("albedo", cache.albBuf, oidn::Format::Float3, w, h);
            if (wantNrm) cache.filter.setImage("normal", cache.nrmBuf, oidn::Format::Float3, w, h);
            cache.filter.setImage("output", cache.outBuf, oidn::Format::Float3, w, h);
            cache.filter.set("hdr", true);
            cache.filter.set("cleanAux", true);
            cache.filter.commit();
            cache.w = w; cache.h = h;
            cache.hasAlb = wantAlb; cache.hasNrm = wantNrm;
        }

        cache.colorBuf.write(0, bytes, beautyRgb.data());
        if (wantAlb) cache.albBuf.write(0, bytes, albedoRgb->data());
        if (wantNrm) cache.nrmBuf.write(0, bytes, normalRgb->data());
        cache.filter.execute();

        const char* err = nullptr;
        if (cache.dev.getError(err) != oidn::Error::None) {
            std::cerr << "[OIDN] Error: " << (err ? err : "unknown") << "\n";
            cache = OidnCache{};
            return false;
        }
        cache.outBuf.read(0, bytes, beautyRgb.data());
        return true;
    } catch (...) {
        return false;
    }
#else
    (void)beautyRgb; (void)albedoRgb; (void)normalRgb; (void)w; (void)h;
    return false;
#endif
}

} // namespace sexcrandr::wgpu_app
