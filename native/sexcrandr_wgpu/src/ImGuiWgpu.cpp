#include "ImGuiWgpu.h"

#include <algorithm>
#include <cstring>
#include <vector>

namespace sexcrandr::wgpu_app {

namespace {

const char* kImGuiWgsl = R"(
struct Uniforms {
    mvp : mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> u : Uniforms;
@group(1) @binding(0) var sFont : sampler;
@group(1) @binding(1) var tFont : texture_2d<f32>;

struct VsIn {
    @location(0) pos : vec2<f32>,
    @location(1) uv  : vec2<f32>,
    @location(2) col : vec4<f32>,
};
struct VsOut {
    @builtin(position) pos : vec4<f32>,
    @location(0) uv        : vec2<f32>,
    @location(1) col       : vec4<f32>,
};

@vertex
fn vs_main(v : VsIn) -> VsOut {
    var out : VsOut;
    out.pos = u.mvp * vec4<f32>(v.pos, 0.0, 1.0);
    out.uv = v.uv;
    out.col = v.col;
    return out;
}

@fragment
fn fs_main(in : VsOut) -> @location(0) vec4<f32> {
    return in.col * textureSample(tFont, sFont, in.uv);
}
)";

} // namespace

bool ImGuiWgpu::init(const WgpuContext& ctx, WGPUTextureFormat targetFormat) {
    WGPUSamplerDescriptor sd{};
    sd.magFilter = WGPUFilterMode_Linear;
    sd.minFilter = WGPUFilterMode_Linear;
    sd.mipmapFilter = WGPUMipmapFilterMode_Linear;
    sd.addressModeU = WGPUAddressMode_ClampToEdge;
    sd.addressModeV = WGPUAddressMode_ClampToEdge;
    sd.addressModeW = WGPUAddressMode_ClampToEdge;
    sd.maxAnisotropy = 1;
    mSampler = wgpuDeviceCreateSampler(ctx.device, &sd);

    WGPUBindGroupLayoutEntry uEntry{};
    uEntry.binding = 0;
    uEntry.visibility = WGPUShaderStage_Vertex;
    uEntry.buffer.type = WGPUBufferBindingType_Uniform;
    WGPUBindGroupLayoutDescriptor uBglDesc{};
    uBglDesc.entryCount = 1;
    uBglDesc.entries = &uEntry;
    mUniformBGL = wgpuDeviceCreateBindGroupLayout(ctx.device, &uBglDesc);

    WGPUBindGroupLayoutEntry tEntries[2]{};
    tEntries[0].binding = 0;
    tEntries[0].visibility = WGPUShaderStage_Fragment;
    tEntries[0].sampler.type = WGPUSamplerBindingType_Filtering;
    tEntries[1].binding = 1;
    tEntries[1].visibility = WGPUShaderStage_Fragment;
    tEntries[1].texture.sampleType = WGPUTextureSampleType_Float;
    tEntries[1].texture.viewDimension = WGPUTextureViewDimension_2D;
    WGPUBindGroupLayoutDescriptor tBglDesc{};
    tBglDesc.entryCount = 2;
    tBglDesc.entries = tEntries;
    mTextureBGL = wgpuDeviceCreateBindGroupLayout(ctx.device, &tBglDesc);

    mUniformBuf = ctx.createBuffer(nullptr, 64, WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst, "imgui_ubo");
    WGPUBindGroupEntry uBgE{};
    uBgE.binding = 0;
    uBgE.buffer = mUniformBuf;
    uBgE.size = 64;
    WGPUBindGroupDescriptor uBgDesc{};
    uBgDesc.layout = mUniformBGL;
    uBgDesc.entryCount = 1;
    uBgDesc.entries = &uBgE;
    mUniformBG = wgpuDeviceCreateBindGroup(ctx.device, &uBgDesc);

    WGPUBindGroupLayout bgls[2] = {mUniformBGL, mTextureBGL};
    WGPUPipelineLayoutDescriptor pld{};
    pld.bindGroupLayoutCount = 2;
    pld.bindGroupLayouts = bgls;
    WGPUPipelineLayout pl = wgpuDeviceCreatePipelineLayout(ctx.device, &pld);

    WGPUShaderModule mod = ctx.createShaderModule(kImGuiWgsl, "imgui_wgsl");

    WGPUVertexAttribute attrs[3]{};
    attrs[0].format = WGPUVertexFormat_Float32x2;
    attrs[0].offset = offsetof(ImDrawVert, pos);
    attrs[0].shaderLocation = 0;
    attrs[1].format = WGPUVertexFormat_Float32x2;
    attrs[1].offset = offsetof(ImDrawVert, uv);
    attrs[1].shaderLocation = 1;
    attrs[2].format = WGPUVertexFormat_Unorm8x4;
    attrs[2].offset = offsetof(ImDrawVert, col);
    attrs[2].shaderLocation = 2;

    WGPUVertexBufferLayout vbl{};
    vbl.arrayStride = sizeof(ImDrawVert);
    vbl.stepMode = WGPUVertexStepMode_Vertex;
    vbl.attributeCount = 3;
    vbl.attributes = attrs;

    WGPUBlendState blend{};
    blend.color.operation = WGPUBlendOperation_Add;
    blend.color.srcFactor = WGPUBlendFactor_SrcAlpha;
    blend.color.dstFactor = WGPUBlendFactor_OneMinusSrcAlpha;
    blend.alpha.operation = WGPUBlendOperation_Add;
    blend.alpha.srcFactor = WGPUBlendFactor_One;
    blend.alpha.dstFactor = WGPUBlendFactor_OneMinusSrcAlpha;

    WGPUColorTargetState colorTarget{};
    colorTarget.format = targetFormat;
    colorTarget.blend = &blend;
    colorTarget.writeMask = WGPUColorWriteMask_All;

    WGPUFragmentState frag{};
    frag.module = mod;
    frag.entryPoint = wgpuStr("fs_main");
    frag.targetCount = 1;
    frag.targets = &colorTarget;

    WGPURenderPipelineDescriptor rpd{};
    rpd.label = wgpuStr("imgui_pipeline");
    rpd.layout = pl;
    rpd.vertex.module = mod;
    rpd.vertex.entryPoint = wgpuStr("vs_main");
    rpd.vertex.bufferCount = 1;
    rpd.vertex.buffers = &vbl;
    rpd.primitive.topology = WGPUPrimitiveTopology_TriangleList;
    rpd.primitive.cullMode = WGPUCullMode_None;
    rpd.multisample.count = 1;
    rpd.multisample.mask = 0xFFFFFFFFu;
    rpd.fragment = &frag;

    mPipeline = wgpuDeviceCreateRenderPipeline(ctx.device, &rpd);
    wgpuShaderModuleRelease(mod);
    wgpuPipelineLayoutRelease(pl);

    uploadFontAtlas(ctx);
    return mPipeline != nullptr;
}

void ImGuiWgpu::uploadFontAtlas(const WgpuContext& ctx) {
    ImGuiIO& io = ImGui::GetIO();
    unsigned char* pixels = nullptr;
    int w = 0, h = 0;
    io.Fonts->GetTexDataAsRGBA32(&pixels, &w, &h);
    if (!pixels || w <= 0 || h <= 0) return;

    if (mFontBG) { wgpuBindGroupRelease(mFontBG); mFontBG = nullptr; }
    mFontTex.release();
    mFontTex = ctx.createTextureRGBA8(pixels, static_cast<uint32_t>(w), static_cast<uint32_t>(h),
                                      false, false, "imgui_font");
    WGPUBindGroupEntry entries[2]{};
    entries[0].binding = 0;
    entries[0].sampler = mSampler;
    entries[1].binding = 1;
    entries[1].textureView = mFontTex.view;
    WGPUBindGroupDescriptor bgd{};
    bgd.layout = mTextureBGL;
    bgd.entryCount = 2;
    bgd.entries = entries;
    mFontBG = wgpuDeviceCreateBindGroup(ctx.device, &bgd);
    io.Fonts->SetTexID(reinterpret_cast<ImTextureID>(mFontBG));
}

void ImGuiWgpu::render(const WgpuContext& ctx, WGPURenderPassEncoder pass, ImDrawData* drawData) {
    if (!drawData || drawData->TotalVtxCount <= 0 || !mPipeline) return;
    const int fbW = static_cast<int>(drawData->DisplaySize.x * drawData->FramebufferScale.x);
    const int fbH = static_cast<int>(drawData->DisplaySize.y * drawData->FramebufferScale.y);
    if (fbW <= 0 || fbH <= 0) return;

    const size_t vBytes = static_cast<size_t>(drawData->TotalVtxCount) * sizeof(ImDrawVert);
    const size_t iBytes = static_cast<size_t>(drawData->TotalIdxCount) * sizeof(ImDrawIdx);
    const size_t vAligned = (vBytes + 3) & ~size_t(3);
    const size_t iAligned = (iBytes + 3) & ~size_t(3);

    if (vAligned > mVertexCap) {
        if (mVertexBuf) wgpuBufferRelease(mVertexBuf);
        mVertexCap = std::max(vAligned, mVertexCap * 2 + 4096);
        mVertexBuf = ctx.createBuffer(nullptr, mVertexCap, WGPUBufferUsage_Vertex | WGPUBufferUsage_CopyDst, "imgui_vb");
    }
    if (iAligned > mIndexCap) {
        if (mIndexBuf) wgpuBufferRelease(mIndexBuf);
        mIndexCap = std::max(iAligned, mIndexCap * 2 + 4096);
        mIndexBuf = ctx.createBuffer(nullptr, mIndexCap, WGPUBufferUsage_Index | WGPUBufferUsage_CopyDst, "imgui_ib");
    }

    std::vector<uint8_t> vStaging(vAligned, 0);
    std::vector<uint8_t> iStaging(iAligned, 0);
    size_t vOff = 0, iOff = 0;
    for (int n = 0; n < drawData->CmdListsCount; ++n) {
        const ImDrawList* cl = drawData->CmdLists[n];
        size_t vb = cl->VtxBuffer.Size * sizeof(ImDrawVert);
        size_t ib = cl->IdxBuffer.Size * sizeof(ImDrawIdx);
        std::memcpy(vStaging.data() + vOff, cl->VtxBuffer.Data, vb);
        std::memcpy(iStaging.data() + iOff, cl->IdxBuffer.Data, ib);
        vOff += vb;
        iOff += ib;
    }
    wgpuQueueWriteBuffer(ctx.queue, mVertexBuf, 0, vStaging.data(), vAligned);
    wgpuQueueWriteBuffer(ctx.queue, mIndexBuf, 0, iStaging.data(), iAligned);

    float L = drawData->DisplayPos.x;
    float R = drawData->DisplayPos.x + drawData->DisplaySize.x;
    float T = drawData->DisplayPos.y;
    float B = drawData->DisplayPos.y + drawData->DisplaySize.y;
    float mvp[16] = {
        2.0f / (R - L), 0.0f, 0.0f, 0.0f,
        0.0f, 2.0f / (T - B), 0.0f, 0.0f,
        0.0f, 0.0f, 0.5f, 0.0f,
        (R + L) / (L - R), (T + B) / (B - T), 0.5f, 1.0f,
    };
    wgpuQueueWriteBuffer(ctx.queue, mUniformBuf, 0, mvp, sizeof(mvp));

    wgpuRenderPassEncoderSetViewport(pass, 0, 0, static_cast<float>(fbW), static_cast<float>(fbH), 0.0f, 1.0f);
    wgpuRenderPassEncoderSetPipeline(pass, mPipeline);
    wgpuRenderPassEncoderSetBindGroup(pass, 0, mUniformBG, 0, nullptr);
    wgpuRenderPassEncoderSetVertexBuffer(pass, 0, mVertexBuf, 0, vAligned);
    wgpuRenderPassEncoderSetIndexBuffer(pass, mIndexBuf,
                                        sizeof(ImDrawIdx) == 2 ? WGPUIndexFormat_Uint16 : WGPUIndexFormat_Uint32,
                                        0, iAligned);

    ImVec2 clipOff = drawData->DisplayPos;
    ImVec2 clipScale = drawData->FramebufferScale;
    int globalVtxOffset = 0;
    uint32_t globalIdxOffset = 0;
    for (int n = 0; n < drawData->CmdListsCount; ++n) {
        const ImDrawList* cl = drawData->CmdLists[n];
        for (int ci = 0; ci < cl->CmdBuffer.Size; ++ci) {
            const ImDrawCmd& cmd = cl->CmdBuffer[ci];
            if (cmd.UserCallback) continue;
            float x0 = std::max(0.0f, (cmd.ClipRect.x - clipOff.x) * clipScale.x);
            float y0 = std::max(0.0f, (cmd.ClipRect.y - clipOff.y) * clipScale.y);
            float x1 = std::min(static_cast<float>(fbW), (cmd.ClipRect.z - clipOff.x) * clipScale.x);
            float y1 = std::min(static_cast<float>(fbH), (cmd.ClipRect.w - clipOff.y) * clipScale.y);
            if (x1 <= x0 || y1 <= y0) continue;
            wgpuRenderPassEncoderSetScissorRect(pass, static_cast<uint32_t>(x0), static_cast<uint32_t>(y0),
                                                static_cast<uint32_t>(x1 - x0), static_cast<uint32_t>(y1 - y0));
            WGPUBindGroup texBg = cmd.GetTexID() ? reinterpret_cast<WGPUBindGroup>(cmd.GetTexID()) : mFontBG;
            wgpuRenderPassEncoderSetBindGroup(pass, 1, texBg, 0, nullptr);
            wgpuRenderPassEncoderDrawIndexed(pass, cmd.ElemCount, 1,
                                             cmd.IdxOffset + globalIdxOffset,
                                             static_cast<int32_t>(cmd.VtxOffset) + globalVtxOffset, 0);
        }
        globalVtxOffset += cl->VtxBuffer.Size;
        globalIdxOffset += cl->IdxBuffer.Size;
    }
}

void ImGuiWgpu::shutdown() {
    if (mFontBG) { wgpuBindGroupRelease(mFontBG); mFontBG = nullptr; }
    mFontTex.release();
    if (mUniformBG) { wgpuBindGroupRelease(mUniformBG); mUniformBG = nullptr; }
    if (mUniformBuf) { wgpuBufferRelease(mUniformBuf); mUniformBuf = nullptr; }
    if (mVertexBuf) { wgpuBufferRelease(mVertexBuf); mVertexBuf = nullptr; }
    if (mIndexBuf) { wgpuBufferRelease(mIndexBuf); mIndexBuf = nullptr; }
    if (mSampler) { wgpuSamplerRelease(mSampler); mSampler = nullptr; }
    if (mTextureBGL) { wgpuBindGroupLayoutRelease(mTextureBGL); mTextureBGL = nullptr; }
    if (mUniformBGL) { wgpuBindGroupLayoutRelease(mUniformBGL); mUniformBGL = nullptr; }
    if (mPipeline) { wgpuRenderPipelineRelease(mPipeline); mPipeline = nullptr; }
}

} // namespace sexcrandr::wgpu_app
