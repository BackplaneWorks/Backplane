#pragma once

#include "WgpuContext.h"
#include <imgui.h>

namespace sexcrandr::wgpu_app {

// Minimal, self-contained Dear ImGui backend targeting wgpu-native v29 (webgpu.h).
class ImGuiWgpu {
  public:
    ~ImGuiWgpu() { shutdown(); }

    bool init(const WgpuContext& ctx, WGPUTextureFormat targetFormat);
    void uploadFontAtlas(const WgpuContext& ctx);
    void render(const WgpuContext& ctx, WGPURenderPassEncoder pass, ImDrawData* drawData);
    void shutdown();

  private:
    WGPURenderPipeline mPipeline = nullptr;
    WGPUBindGroupLayout mUniformBGL = nullptr;
    WGPUBindGroupLayout mTextureBGL = nullptr;
    WGPUBindGroup mUniformBG = nullptr;
    WGPUBindGroup mFontBG = nullptr;
    WGPUBuffer mUniformBuf = nullptr;
    WGPUBuffer mVertexBuf = nullptr;
    WGPUBuffer mIndexBuf = nullptr;
    size_t mVertexCap = 0;
    size_t mIndexCap = 0;
    WGPUSampler mSampler = nullptr;
    GpuTexture mFontTex;
};

} // namespace sexcrandr::wgpu_app
