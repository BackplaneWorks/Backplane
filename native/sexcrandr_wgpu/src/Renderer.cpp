#include "Renderer.h"
#include <stb_image.h>

#ifdef SEXCRANDR_HAS_PNG
#include <png.h>
#else
#include <stb_image_write.h>
#endif

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstring>
#include <cstdlib>
#include <iostream>
#include <future>

namespace sexcrandr::wgpu_app {

namespace {

struct alignas(16) ShadowUboData {
    float lightVP[16];
    float model[16];
    float clipMin[4];
    float clipMax[4];
};

struct alignas(16) FrameUboData {
    float viewProj[16];
    float invViewProj[16];
    float model[16];
    float cameraPos[4];
    float clipMin[4];
    float clipMax[4];
    float boardParams[4];
    float boardParams2[4];
    float maskTint[4];
    float maskBare[4];
    float floorParams[4];
    float matParams[4];
    float matLogoRect[4];
    float deskColor[4];
};

struct alignas(16) MatUboData {
    float baseColor[4];
    float factors[4];
    float brush[4];
    float maps[4];
};

// World-space rectangular emitters shared by raster and ray lighting.
// The fourth components pack half-extents, inverse spread and area.
struct alignas(16) StudioPanel {
    float center[4], right[4], up[4], normal[4], radiance[4];
};

struct alignas(16) LightUboData {
    float viewProj[16];
    float invViewProj[16];
    float lightVP[16];
    float cameraPos[4];
    float studio[4];
    float lightParams[4];
    float screenParams[4];
    float keyDir[4];
    float bgParams[4];
    StudioPanel panels[4];
};

struct alignas(16) PathTraceUboData {
    float invViewProj[16];
    float cameraPos[4];
    float studio[4];
    float lightParams[4];
    float screenInfo[4];
    float bgParams[4];
    float matTint[4];
    float floorInfo[4];
    StudioPanel panels[4];
    float clipMin[4];
    float clipMax[4];
};

struct alignas(16) PostUboData {
    float sampleIndex;
    float exposure;
    float bloomAmount;
    float vignette;
    float toneMode;
    float width;
    float height;
    float filterMode;
    float coc[4]; // pixel radius = abs(depth * coc.x + coc.y)
};

} // namespace

Mat4 DeferredRenderer::assemblyMatrix(bool flipBack) const {
    constexpr float floorClearance = 0.00002f;
    const float cxM = mManifest.boardCenterX_mm * 0.001f;
    const float czM = mManifest.boardCenterZ_mm * 0.001f;
    const float midYM = 0.5f * (mManifest.boardYBot_mm + mManifest.boardYTop_mm) * 0.001f;
    const float lowestY = flipBack ? (midYM - mScene.assemblyMax.y) : (mScene.assemblyMin.y - midYM);
    const float liftY = -lowestY + floorClearance;
    Mat4 toCenter = Mat4::translation({-cxM, -midYM, -czM});
    Mat4 pose = flipBack ? Mat4::rotationZ(kPi) : Mat4::identity();
    return Mat4::translation({0.0f, liftY, 0.0f}) * pose * toCenter;
}

float DeferredRenderer::topPlaneY(bool flipBack) const {
    constexpr float floorClearance = 0.00002f;
    const float midYM = 0.5f * (mManifest.boardYBot_mm + mManifest.boardYTop_mm) * 0.001f;
    const float lowestY = flipBack ? (midYM - mScene.assemblyMax.y) : (mScene.assemblyMin.y - midYM);
    const float liftY = -lowestY + floorClearance;
    return liftY + (flipBack ? (midYM - mManifest.boardYBot_mm * 0.001f)
                             : (mManifest.boardYTop_mm * 0.001f - midYM));
}

void DeferredRenderer::setCutaway(RenderSettings& rs, const std::array<bool, 3>& cut, Vec3 lo, Vec3 hi) const {
    // A little more than the board across, and never less than the parts that hang over it.
    const Vec3 centre = Vec3{mManifest.boardCenterX_mm, 0.0f, mManifest.boardCenterZ_mm} * 0.001f;
    const Vec3 half = Vec3{mManifest.boardSizeX_mm, 0.0f, mManifest.boardSizeZ_mm} * 0.00055f;
    Vec3 a = mScene.assemblyMin, b = mScene.assemblyMax;
    for (int i : {0, 2}) {
        a[i] = std::min(a[i], centre[i] - half[i]);
        b[i] = std::max(b[i], centre[i] + half[i]);
    }
    const Mat4 model = assemblyMatrix(rs.flipBack);
    const Vec3 p = model.transformPoint(a + (b - a) * lo), q = model.transformPoint(a + (b - a) * hi);
    constexpr float kPad = 1e-5f; // keep faces on an uncut side, and min below max
    for (int i = 0; i < 3; ++i) {
        rs.clipMin[i] = cut[i] ? std::min(p[i], q[i]) - kPad : 0.0f;
        rs.clipMax[i] = cut[i] ? std::max(p[i], q[i]) + kPad : 0.0f;
    }
}

bool DeferredRenderer::init(const WgpuContext& ctx, const std::filesystem::path& assetsDir,
                            const std::filesystem::path& shadersDir, WGPUTextureFormat displayFormat) {
    mDisplayFormat = displayFormat;

    WGPUSamplerDescriptor sd{};
    sd.magFilter = WGPUFilterMode_Linear;
    sd.minFilter = WGPUFilterMode_Linear;
    sd.mipmapFilter = WGPUMipmapFilterMode_Linear;
    sd.addressModeU = WGPUAddressMode_Repeat;
    sd.addressModeV = WGPUAddressMode_Repeat;
    sd.addressModeW = WGPUAddressMode_Repeat;
    sd.maxAnisotropy = 8;
    mLinearSampler = wgpuDeviceCreateSampler(ctx.device, &sd);

    WGPUSamplerDescriptor csd = sd;
    csd.magFilter = WGPUFilterMode_Nearest;
    csd.minFilter = WGPUFilterMode_Nearest;
    csd.mipmapFilter = WGPUMipmapFilterMode_Nearest;
    csd.addressModeU = WGPUAddressMode_ClampToEdge;
    csd.addressModeV = WGPUAddressMode_ClampToEdge;
    csd.addressModeW = WGPUAddressMode_ClampToEdge;
    csd.maxAnisotropy = 1;
    mClampSampler = wgpuDeviceCreateSampler(ctx.device, &csd);

    mWhiteTex = ctx.createSolidTexture(255, 255, 255, 255, false);
    mBlackTex = ctx.createSolidTexture(0, 0, 0, 0, false);
    mFlatNormalTex = ctx.createSolidTexture(128, 128, 255, 255, false);
    mHdriTex = ctx.loadHdrTexture("");
    mRtIndirect = ctx.createSolidTexture(0, 0, 0, 0, false);

    auto logoPath = assetsDir / "mat_logo.png";
    mMatLogoTex = std::filesystem::is_regular_file(logoPath) ? ctx.loadPngTexture(logoPath, false, true)
                                                     : ctx.createSolidTexture(0, 0, 0, 0, false);
    mFloorShadowTex = ctx.createSolidTexture(255, 255, 255, 255, false);

    mShadowUbo = ctx.createBuffer(nullptr, sizeof(ShadowUboData), WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst, "shadow_ubo");
    mFrameUbo = ctx.createBuffer(nullptr, sizeof(FrameUboData), WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst, "frame_ubo");
    mLightUbo = ctx.createBuffer(nullptr, sizeof(LightUboData), WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst, "light_ubo");
    mPtUbo = ctx.createBuffer(nullptr, sizeof(PathTraceUboData), WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst, "pt_ubo");
    mPostUbo = ctx.createBuffer(nullptr, sizeof(PostUboData), WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst, "post_ubo");

    MatUboData slateMat{};
    slateMat.maps[3] = static_cast<float>(MeshRole::Slate);
    mSlateMatUbo = ctx.createBuffer(&slateMat, sizeof(slateMat), WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst, "slate_mat_ubo");

    // Large floor / cutting mat plane at y = 0 (3 m x 3 m)
    const float S = 1.5f;
    const GpuVertex slateVerts[4] = {
        {{-S, 0, -S}, {0, 1, 0}, {1, 0, 0, 1}, {0, 0}},
        {{ S, 0, -S}, {0, 1, 0}, {1, 0, 0, 1}, {1, 0}},
        {{ S, 0,  S}, {0, 1, 0}, {1, 0, 0, 1}, {1, 1}},
        {{-S, 0,  S}, {0, 1, 0}, {1, 0, 0, 1}, {0, 1}},
    };
    const uint32_t slateIdx[6] = {0, 2, 1, 0, 3, 2};
    mSlateVertexBuf = ctx.createBuffer(slateVerts, sizeof(slateVerts), WGPUBufferUsage_Vertex, "slate_vb");
    mSlateIndexBuf = ctx.createBuffer(slateIdx, sizeof(slateIdx), WGPUBufferUsage_Index, "slate_ib");

    // Shadow map depth texture
    mShadowDepth = ctx.createRenderTarget(kShadowSize, kShadowSize, WGPUTextureFormat_Depth32Float, 0, "shadow_depth");

    createPipelines(ctx, shadersDir, displayFormat);

    // Shadow bind group
    WGPUBindGroupEntry sbe{};
    sbe.binding = 0; sbe.buffer = mShadowUbo; sbe.size = sizeof(ShadowUboData);
    WGPUBindGroupDescriptor sbgd{};
    sbgd.layout = mShadowBGL; sbgd.entryCount = 1; sbgd.entries = &sbe;
    mShadowBG = wgpuDeviceCreateBindGroup(ctx.device, &sbgd);

    // Slate material bind group
    WGPUBindGroupEntry smE[5]{};
    smE[0].binding = 0; smE[0].buffer = mSlateMatUbo; smE[0].size = sizeof(MatUboData);
    smE[1].binding = 1; smE[1].textureView = mWhiteTex.view;
    smE[2].binding = 2; smE[2].textureView = mWhiteTex.view;
    smE[3].binding = 3; smE[3].textureView = mFlatNormalTex.view;
    smE[4].binding = 4; smE[4].textureView = mBlackTex.view;
    WGPUBindGroupDescriptor smD{};
    smD.layout = mMatBGL; smD.entryCount = 5; smD.entries = smE;
    mSlateMatBG = wgpuDeviceCreateBindGroup(ctx.device, &smD);

    return mGBufPipe != nullptr && mLightPipe != nullptr && mAccumPipe != nullptr;
}

void DeferredRenderer::createPipelines(const WgpuContext& ctx, const std::filesystem::path& shadersDir,
                                       WGPUTextureFormat displayFormat) {
    // 1. Shadow pipeline
    {
        WGPUBindGroupLayoutEntry e{};
        e.binding = 0;
        e.visibility = WGPUShaderStage_Vertex | WGPUShaderStage_Fragment;
        e.buffer.type = WGPUBufferBindingType_Uniform;
        WGPUBindGroupLayoutDescriptor d{}; d.entryCount = 1; d.entries = &e;
        mShadowBGL = wgpuDeviceCreateBindGroupLayout(ctx.device, &d);

        WGPUPipelineLayoutDescriptor pld{}; pld.bindGroupLayoutCount = 1; pld.bindGroupLayouts = &mShadowBGL;
        WGPUPipelineLayout pl = wgpuDeviceCreatePipelineLayout(ctx.device, &pld);

        WGPUShaderModule mod = ctx.loadShaderFile(shadersDir / "shadow.wgsl");
        WGPUVertexAttribute attr{};
        attr.format = WGPUVertexFormat_Float32x3; attr.offset = 0; attr.shaderLocation = 0;
        WGPUVertexBufferLayout vbl{};
        vbl.arrayStride = sizeof(GpuVertex); vbl.stepMode = WGPUVertexStepMode_Vertex;
        vbl.attributeCount = 1; vbl.attributes = &attr;

        WGPUDepthStencilState ds{};
        ds.format = WGPUTextureFormat_Depth32Float;
        ds.depthWriteEnabled = WGPUOptionalBool_True;
        ds.depthCompare = WGPUCompareFunction_Less;
        ds.depthBias = 2;
        ds.depthBiasSlopeScale = 1.5f;

        WGPUFragmentState frag{};
        frag.module = mod; frag.entryPoint = wgpuStr("fs_main"); frag.targetCount = 0;

        WGPURenderPipelineDescriptor rpd{};
        rpd.label = wgpuStr("shadow_pipe");
        rpd.layout = pl;
        rpd.vertex.module = mod; rpd.vertex.entryPoint = wgpuStr("vs_main");
        rpd.vertex.bufferCount = 1; rpd.vertex.buffers = &vbl;
        rpd.primitive.topology = WGPUPrimitiveTopology_TriangleList;
        rpd.primitive.cullMode = WGPUCullMode_None;
        rpd.depthStencil = &ds;
        rpd.multisample.count = 1; rpd.multisample.mask = 0xFFFFFFFFu;
        rpd.fragment = &frag;
        mShadowPipe = wgpuDeviceCreateRenderPipeline(ctx.device, &rpd);
        wgpuShaderModuleRelease(mod);
        wgpuPipelineLayoutRelease(pl);
    }

    // 2. G-Buffer pipeline (5 x RGBA16Float MRTs + Depth32Float)
    {
        WGPUBindGroupLayoutEntry fe[4]{};
        fe[0].binding = 0; fe[0].visibility = WGPUShaderStage_Vertex | WGPUShaderStage_Fragment; fe[0].buffer.type = WGPUBufferBindingType_Uniform;
        fe[1].binding = 1; fe[1].visibility = WGPUShaderStage_Fragment; fe[1].sampler.type = WGPUSamplerBindingType_Filtering;
        fe[2].binding = 2; fe[2].visibility = WGPUShaderStage_Fragment; fe[2].texture.sampleType = WGPUTextureSampleType_Float; fe[2].texture.viewDimension = WGPUTextureViewDimension_2D;
        fe[3].binding = 3; fe[3].visibility = WGPUShaderStage_Fragment; fe[3].texture.sampleType = WGPUTextureSampleType_Float; fe[3].texture.viewDimension = WGPUTextureViewDimension_2D;
        WGPUBindGroupLayoutDescriptor fd{}; fd.entryCount = 4; fd.entries = fe;
        mFrameBGL = wgpuDeviceCreateBindGroupLayout(ctx.device, &fd);

        WGPUBindGroupLayoutEntry me[5]{};
        me[0].binding = 0; me[0].visibility = WGPUShaderStage_Vertex | WGPUShaderStage_Fragment; me[0].buffer.type = WGPUBufferBindingType_Uniform;
        for (int i = 1; i <= 4; ++i) {
            me[i].binding = static_cast<uint32_t>(i);
            me[i].visibility = WGPUShaderStage_Fragment;
            me[i].texture.sampleType = WGPUTextureSampleType_Float;
            me[i].texture.viewDimension = WGPUTextureViewDimension_2D;
        }
        WGPUBindGroupLayoutDescriptor md{}; md.entryCount = 5; md.entries = me;
        mMatBGL = wgpuDeviceCreateBindGroupLayout(ctx.device, &md);

        WGPUBindGroupLayout bgls[2] = {mFrameBGL, mMatBGL};
        WGPUPipelineLayoutDescriptor pld{}; pld.bindGroupLayoutCount = 2; pld.bindGroupLayouts = bgls;
        WGPUPipelineLayout pl = wgpuDeviceCreatePipelineLayout(ctx.device, &pld);

        WGPUShaderModule mod = ctx.loadShaderFile(shadersDir / "gbuffer.wgsl");

        WGPUVertexAttribute attrs[4]{};
        attrs[0].format = WGPUVertexFormat_Float32x3; attrs[0].offset = offsetof(GpuVertex, pos);     attrs[0].shaderLocation = 0;
        attrs[1].format = WGPUVertexFormat_Float32x3; attrs[1].offset = offsetof(GpuVertex, normal);  attrs[1].shaderLocation = 1;
        attrs[2].format = WGPUVertexFormat_Float32x4; attrs[2].offset = offsetof(GpuVertex, tangent); attrs[2].shaderLocation = 2;
        attrs[3].format = WGPUVertexFormat_Float32x2; attrs[3].offset = offsetof(GpuVertex, uv);      attrs[3].shaderLocation = 3;

        WGPUVertexBufferLayout vbl{};
        vbl.arrayStride = sizeof(GpuVertex); vbl.stepMode = WGPUVertexStepMode_Vertex;
        vbl.attributeCount = 4; vbl.attributes = attrs;

        WGPUColorTargetState targets[5]{};
        for (int i = 0; i < 5; ++i) {
            targets[i].format = WGPUTextureFormat_RGBA16Float;
            targets[i].writeMask = WGPUColorWriteMask_All;
        }

        WGPUDepthStencilState ds{};
        ds.format = WGPUTextureFormat_Depth32Float;
        ds.depthWriteEnabled = WGPUOptionalBool_True;
        ds.depthCompare = WGPUCompareFunction_Less;

        WGPUFragmentState frag{};
        frag.module = mod; frag.entryPoint = wgpuStr("fs_main");
        frag.targetCount = 5; frag.targets = targets;

        WGPURenderPipelineDescriptor rpd{};
        rpd.label = wgpuStr("gbuffer_pipe");
        rpd.layout = pl;
        rpd.vertex.module = mod; rpd.vertex.entryPoint = wgpuStr("vs_main");
        rpd.vertex.bufferCount = 1; rpd.vertex.buffers = &vbl;
        rpd.primitive.topology = WGPUPrimitiveTopology_TriangleList;
        rpd.primitive.cullMode = WGPUCullMode_None;
        rpd.depthStencil = &ds;
        rpd.multisample.count = 1; rpd.multisample.mask = 0xFFFFFFFFu;
        rpd.fragment = &frag;
        mGBufPipe = wgpuDeviceCreateRenderPipeline(ctx.device, &rpd);
        wgpuShaderModuleRelease(mod);
        wgpuPipelineLayoutRelease(pl);
    }

    // 3. Deferred Lighting pipeline (full-screen triangle -> RGBA32Float HDR)
    {
        WGPUBindGroupLayoutEntry le[12]{};
        le[0].binding = 0; le[0].visibility = WGPUShaderStage_Fragment; le[0].buffer.type = WGPUBufferBindingType_Uniform;
        le[1].binding = 1; le[1].visibility = WGPUShaderStage_Fragment; le[1].sampler.type = WGPUSamplerBindingType_Filtering;
        le[2].binding = 2; le[2].visibility = WGPUShaderStage_Fragment; le[2].sampler.type = WGPUSamplerBindingType_NonFiltering;
        for (int i = 3; i <= 7; ++i) {
            le[i].binding = static_cast<uint32_t>(i);
            le[i].visibility = WGPUShaderStage_Fragment;
            le[i].texture.sampleType = WGPUTextureSampleType_Float;
            le[i].texture.viewDimension = WGPUTextureViewDimension_2D;
        }
        le[8].binding = 8; le[8].visibility = WGPUShaderStage_Fragment; le[8].texture.sampleType = WGPUTextureSampleType_Depth; le[8].texture.viewDimension = WGPUTextureViewDimension_2D;
        le[9].binding = 9; le[9].visibility = WGPUShaderStage_Fragment; le[9].texture.sampleType = WGPUTextureSampleType_Depth; le[9].texture.viewDimension = WGPUTextureViewDimension_2D;
        le[10].binding = 10; le[10].visibility = WGPUShaderStage_Fragment; le[10].texture.sampleType = WGPUTextureSampleType_Float; le[10].texture.viewDimension = WGPUTextureViewDimension_2D;
        le[11].binding = 11; le[11].visibility = WGPUShaderStage_Fragment; le[11].texture.sampleType = WGPUTextureSampleType_Float; le[11].texture.viewDimension = WGPUTextureViewDimension_2D;

        WGPUBindGroupLayoutDescriptor ld{}; ld.entryCount = 12; ld.entries = le;
        mLightBGL = wgpuDeviceCreateBindGroupLayout(ctx.device, &ld);

        WGPUPipelineLayoutDescriptor pld{}; pld.bindGroupLayoutCount = 1; pld.bindGroupLayouts = &mLightBGL;
        WGPUPipelineLayout pl = wgpuDeviceCreatePipelineLayout(ctx.device, &pld);
        WGPUShaderModule mod = ctx.loadShaderFile(shadersDir / "deferred_lighting.wgsl");

        WGPUColorTargetState ct{};
        ct.format = WGPUTextureFormat_RGBA32Float;
        ct.writeMask = WGPUColorWriteMask_All;

        WGPUFragmentState frag{};
        frag.module = mod; frag.entryPoint = wgpuStr("fs_main");
        frag.targetCount = 1; frag.targets = &ct;

        WGPURenderPipelineDescriptor rpd{};
        rpd.label = wgpuStr("deferred_lighting_pipe");
        rpd.layout = pl;
        rpd.vertex.module = mod; rpd.vertex.entryPoint = wgpuStr("vs_main");
        rpd.primitive.topology = WGPUPrimitiveTopology_TriangleList;
        rpd.multisample.count = 1; rpd.multisample.mask = 0xFFFFFFFFu;
        rpd.fragment = &frag;
        mLightPipe = wgpuDeviceCreateRenderPipeline(ctx.device, &rpd);
        wgpuShaderModuleRelease(mod);
        wgpuPipelineLayoutRelease(pl);
    }

    // 4. Accumulate & Tonemap pipelines
    {
        WGPUBindGroupLayoutEntry pe[5]{};
        pe[0].binding = 0; pe[0].visibility = WGPUShaderStage_Fragment; pe[0].buffer.type = WGPUBufferBindingType_Uniform;
        pe[1].binding = 1; pe[1].visibility = WGPUShaderStage_Fragment; pe[1].sampler.type = WGPUSamplerBindingType_NonFiltering;
        pe[2].binding = 2; pe[2].visibility = WGPUShaderStage_Fragment; pe[2].texture.sampleType = WGPUTextureSampleType_UnfilterableFloat; pe[2].texture.viewDimension = WGPUTextureViewDimension_2D;
        pe[3].binding = 3; pe[3].visibility = WGPUShaderStage_Fragment; pe[3].texture.sampleType = WGPUTextureSampleType_UnfilterableFloat; pe[3].texture.viewDimension = WGPUTextureViewDimension_2D;
        pe[4].binding = 4; pe[4].visibility = WGPUShaderStage_Fragment;
        pe[4].texture.sampleType = WGPUTextureSampleType_Depth;
        pe[4].texture.viewDimension = WGPUTextureViewDimension_2D;
        WGPUBindGroupLayoutDescriptor pd{}; pd.entryCount = 5; pd.entries = pe;
        mPostBGL = wgpuDeviceCreateBindGroupLayout(ctx.device, &pd);

        WGPUPipelineLayoutDescriptor pld{}; pld.bindGroupLayoutCount = 1; pld.bindGroupLayouts = &mPostBGL;
        WGPUPipelineLayout pl = wgpuDeviceCreatePipelineLayout(ctx.device, &pld);
        WGPUShaderModule mod = ctx.loadShaderFile(shadersDir / "accum_tonemap.wgsl");

        auto makePostPipe = [&](const char* entry, WGPUTextureFormat fmt, const char* label) {
            WGPUColorTargetState ct{};
            ct.format = fmt; ct.writeMask = WGPUColorWriteMask_All;
            WGPUFragmentState frag{};
            frag.module = mod; frag.entryPoint = wgpuStr(entry);
            frag.targetCount = 1; frag.targets = &ct;
            WGPURenderPipelineDescriptor rpd{};
            rpd.label = wgpuStr(label);
            rpd.layout = pl;
            rpd.vertex.module = mod; rpd.vertex.entryPoint = wgpuStr("vs_main");
            rpd.primitive.topology = WGPUPrimitiveTopology_TriangleList;
            rpd.multisample.count = 1; rpd.multisample.mask = 0xFFFFFFFFu;
            rpd.fragment = &frag;
            return wgpuDeviceCreateRenderPipeline(ctx.device, &rpd);
        };

        mAccumPipe = makePostPipe("fs_accum", WGPUTextureFormat_RGBA32Float, "accum_pipe");
        mTonemapDisplayPipe = makePostPipe("fs_tonemap", displayFormat, "tonemap_display_pipe");
        mTonemapRgba8Pipe = makePostPipe("fs_tonemap", WGPUTextureFormat_RGBA8Unorm, "tonemap_rgba8_pipe");
        wgpuShaderModuleRelease(mod);
        wgpuPipelineLayoutRelease(pl);
    }

    mShaderDir = shadersDir;
}

// Only needed once the BVH is ready. Keep compilation off the initial raster path.
void DeferredRenderer::createTracePipeline(const WgpuContext& ctx) {
    const auto& shadersDir = mShaderDir;
    // 5. Stage 2 GPU Compute Multi-Bounce MIS Path Tracer / Real-Time RT GI pipeline
    if (std::filesystem::is_regular_file(shadersDir / "pathtrace.wgsl")) {
        WGPUBindGroupLayoutEntry e0[17]{};
        e0[0].binding = 0; e0[0].visibility = WGPUShaderStage_Compute; e0[0].buffer.type = WGPUBufferBindingType_Uniform;
        e0[1].binding = 1; e0[1].visibility = WGPUShaderStage_Compute; e0[1].sampler.type = WGPUSamplerBindingType_Filtering;
        for (int i = 2; i <= 4; ++i) {
            e0[i].binding = static_cast<uint32_t>(i);
            e0[i].visibility = WGPUShaderStage_Compute;
            e0[i].buffer.type = WGPUBufferBindingType_ReadOnlyStorage;
        }
        for (int i = 5; i <= 9; ++i) {
            e0[i].binding = static_cast<uint32_t>(i);
            e0[i].visibility = WGPUShaderStage_Compute;
            e0[i].texture.sampleType = WGPUTextureSampleType_Float;
            e0[i].texture.viewDimension = WGPUTextureViewDimension_2D;
        }
        e0[10].binding = 10; e0[10].visibility = WGPUShaderStage_Compute; e0[10].texture.sampleType = WGPUTextureSampleType_Depth; e0[10].texture.viewDimension = WGPUTextureViewDimension_2D;
        for (int i = 11; i <= 15; ++i) {
            e0[i].binding = static_cast<uint32_t>(i);
            e0[i].visibility = WGPUShaderStage_Compute;
            e0[i].texture.sampleType = WGPUTextureSampleType_Float;
            e0[i].texture.viewDimension = WGPUTextureViewDimension_2D;
        }
        e0[16] = e0[3];
        e0[16].binding = 16;
        WGPUBindGroupLayoutDescriptor d0{}; d0.entryCount = 17; d0.entries = e0;
        mPtBGL0 = wgpuDeviceCreateBindGroupLayout(ctx.device, &d0);

        WGPUBindGroupLayoutEntry e1[3]{};
        for (int i = 0; i < 3; ++i) {
            e1[i].binding = static_cast<uint32_t>(i);
            e1[i].visibility = WGPUShaderStage_Compute;
            e1[i].storageTexture.access = WGPUStorageTextureAccess_WriteOnly;
            e1[i].storageTexture.format = WGPUTextureFormat_RGBA32Float;
            e1[i].storageTexture.viewDimension = WGPUTextureViewDimension_2D;
        }
        WGPUBindGroupLayoutDescriptor d1{}; d1.entryCount = 3; d1.entries = e1;
        mPtBGL1 = wgpuDeviceCreateBindGroupLayout(ctx.device, &d1);

        WGPUBindGroupLayout bgls[2] = {mPtBGL0, mPtBGL1};
        WGPUPipelineLayoutDescriptor pld{}; pld.bindGroupLayoutCount = 2; pld.bindGroupLayouts = bgls;
        WGPUPipelineLayout pl = wgpuDeviceCreatePipelineLayout(ctx.device, &pld);
        WGPUShaderModule mod = ctx.loadShaderFile(shadersDir / "pathtrace.wgsl");

        WGPUComputePipelineDescriptor cpd{};
        cpd.label = wgpuStr("pathtrace_pipe");
        cpd.layout = pl;
        cpd.compute.module = mod;
        cpd.compute.entryPoint = wgpuStr("cs_main");
        mPtPipe = wgpuDeviceCreateComputePipeline(ctx.device, &cpd);
        wgpuShaderModuleRelease(mod);
        wgpuPipelineLayoutRelease(pl);
    }
}

void DeferredRenderer::buildFloorShadowMap(const WgpuContext& ctx, bool flipBack) {
    // Soft analytical board perimeter shadow map (256x256, matches Filament floorShadowMap)
    const uint32_t N = 256;
    const float diag = 0.001f * std::hypot(mManifest.boardSizeX_mm, mManifest.boardSizeZ_mm);
    const float span = std::max(0.08f, diag * 2.2f);
    const float hx = mManifest.boardSizeX_mm * 0.0005f;
    const float hz = mManifest.boardSizeZ_mm * 0.0005f;
    std::vector<uint8_t> pixels(N * N * 4, 255);
    for (uint32_t y = 0; y < N; ++y) {
        float wz = ((static_cast<float>(y) + 0.5f) / N - 0.5f) * span;
        for (uint32_t x = 0; x < N; ++x) {
            float wx = ((static_cast<float>(x) + 0.5f) / N - 0.5f) * span;
            float dx = std::max(0.0f, std::abs(wx) - hx);
            float dz = std::max(0.0f, std::abs(wz) - hz);
            float d = std::hypot(dx, dz);
            // Smooth ambient contact drop-off right under and around the board footprint
            float under = (std::abs(wx) <= hx && std::abs(wz) <= hz) ? 0.30f : 1.0f;
            float halo = 1.0f - 0.62f * std::exp(-d / std::max(0.004f, diag * 0.065f));
            float v = std::min(under, halo);
            uint8_t b = static_cast<uint8_t>(std::clamp(v * 255.0f, 0.0f, 255.0f));
            uint8_t* p = &pixels[(y * N + x) * 4];
            p[0] = p[1] = p[2] = b; p[3] = 255;
        }
    }
    mFloorShadowTex.release();
    mFloorShadowTex = ctx.createTextureRGBA8(pixels.data(), N, N, false, true, "floor_shadow");
    (void)flipBack;

    if (mFrameBG) { wgpuBindGroupRelease(mFrameBG); mFrameBG = nullptr; }
    WGPUBindGroupEntry fe[4]{};
    fe[0].binding = 0; fe[0].buffer = mFrameUbo; fe[0].size = sizeof(FrameUboData);
    fe[1].binding = 1; fe[1].sampler = mLinearSampler;
    fe[2].binding = 2; fe[2].textureView = mFloorShadowTex.view;
    fe[3].binding = 3; fe[3].textureView = mMatLogoTex.view;
    WGPUBindGroupDescriptor fbgd{};
    fbgd.layout = mFrameBGL; fbgd.entryCount = 4; fbgd.entries = fe;
    mFrameBG = wgpuDeviceCreateBindGroup(ctx.device, &fbgd);
}

// CPU-only work can run while the window acquires its GPU and compiles
// raster pipelines. Futures own the paths, including during early shutdown.
void DeferredRenderer::prefetchScene(const SceneManifest& manifest) {
    mGeometry = std::async(std::launch::async, [manifest] { return loadSceneGeometry(manifest); });
    const std::filesystem::path paths[] = {
        manifest.topBaseColor, manifest.botBaseColor, manifest.topSurface, manifest.botSurface,
        manifest.topNormal, manifest.botNormal, manifest.topLayers, manifest.botLayers
    };
    // Bound speculative memory to 512 MiB. Larger maps decode on demand.
    uint64_t budget = 512u << 20;
    for (size_t i = 0; i < mImages.size(); ++i) {
        int w, h, channels;
        auto name = paths[i].string();
        if (!stbi_info(name.c_str(), &w, &h, &channels) || w <= 0 || h <= 0) continue;
        uint64_t bytes = uint64_t(w)*h*4;
        if (bytes > budget) continue;
        budget -= bytes;
        mImages[i] = std::async(std::launch::async, [name] {
            BoardImage image;
            int channels;
            image.data.reset(stbi_load(name.c_str(), &image.w, &image.h, &channels, 4), stbi_image_free);
            return image;
        });
    }
}

bool DeferredRenderer::loadScene(const WgpuContext& ctx, const sexcrandr::SceneManifest& manifest,
                                 const std::filesystem::path& assetsDir) {
    (void)assetsDir;
    // The BVH worker reads mScene until its future is joined.
    mPending = {};
    mManifest = manifest;
    if (!mGeometry.valid()) prefetchScene(manifest);

    // Load board face PBR textures
    mTopBC.release(); mTopSurf.release(); mTopNorm.release(); mTopLay.release();
    mBotBC.release(); mBotSurf.release(); mBotNorm.release(); mBotLay.release();
    auto upload = [&](size_t index, const auto& path) {
        const bool srgb = index < 2;
        if (mImages[index].valid()) {
            auto image = mImages[index].get();
            if (image.data) return ctx.createTextureRGBA8(image.data.get(), image.w, image.h,
                                                          srgb, true, "board");
        }
        if (index >= 6 && !std::filesystem::is_regular_file(path))
            return ctx.createSolidTexture(0, 0, 0, 255, false);
        return ctx.loadPngTexture(path, srgb, true);
    };
    auto bottom = std::async(std::launch::async, [&] {
        mBotBC = upload(1, manifest.botBaseColor);
        mBotNorm = upload(5, manifest.botNormal);
    });
    auto surfaces = std::async(std::launch::async, [&] {
        mTopSurf = upload(2, manifest.topSurface);
        mTopLay = upload(6, manifest.topLayers);
    });
    auto back = std::async(std::launch::async, [&] {
        mBotSurf = upload(3, manifest.botSurface);
        mBotLay = upload(7, manifest.botLayers);
    });
    mTopBC = upload(0, manifest.topBaseColor);
    mTopNorm = upload(4, manifest.topNormal);
    bottom.get();
    surfaces.get();
    back.get();

    mScene = mGeometry.get();
    if (mScene.vertices.empty() || mScene.indices.empty()) {
        std::cerr << "[sexcrandr_wgpu] Empty geometry for scene: " << manifest.boardName << "\n";
        return false;
    }

    if (mVertexBuf) wgpuBufferRelease(mVertexBuf);
    if (mIndexBuf) wgpuBufferRelease(mIndexBuf);
    mVertexBuf = ctx.createBuffer(mScene.vertices.data(), mScene.vertices.size() * sizeof(GpuVertex),
                                  WGPUBufferUsage_Vertex, "scene_vb");
    mIndexBuf = ctx.createBuffer(mScene.indices.data(), mScene.indices.size() * sizeof(uint32_t),
                                 WGPUBufferUsage_Index, "scene_ib");

    // Upload embedded GLB textures (markings atlas, brushed metal maps, STEP textures)
    for (auto& t : mEmbeddedTextures) t.release();
    mEmbeddedTextures.clear();
    mEmbeddedTextures.reserve(mScene.images.size());
    for (const auto& img : mScene.images) {
        mEmbeddedTextures.push_back(ctx.createTextureRGBA8(img.rgba.data(),
                                                           static_cast<uint32_t>(img.width),
                                                           static_cast<uint32_t>(img.height),
                                                           img.srgb, true, "glb_tex"));
    }

    // Create per-material uniform buffers & bind groups
    for (auto& mg : mMaterialsGpu) {
        if (mg.bindGroup) wgpuBindGroupRelease(mg.bindGroup);
        if (mg.uniformBuf) wgpuBufferRelease(mg.uniformBuf);
    }
    mMaterialsGpu.clear();
    mMaterialsGpu.resize(mScene.materials.size());

    for (size_t i = 0; i < mScene.materials.size(); ++i) {
        const auto& lm = mScene.materials[i];
        auto& mg = mMaterialsGpu[i];
        mg.role = lm.role;
        mg.transparent = lm.transparent;

        MatUboData u{};
        for (int k = 0; k < 4; ++k) u.baseColor[k] = lm.baseColor[k];
        u.factors[0] = lm.metallic;
        u.factors[1] = lm.roughness;
        u.factors[2] = lm.clearcoat;
        u.factors[3] = lm.clearcoatRoughness;
        u.brush[0] = lm.anisotropy;
        u.brush[1] = lm.anisotropyDir[0];
        u.brush[2] = lm.anisotropyDir[1];
        u.brush[3] = lm.brushFilter;
        u.maps[0] = lm.baseColorTex >= 0 ? 1.0f : 0.0f;
        u.maps[1] = lm.mrTex >= 0 ? 1.0f : 0.0f;
        u.maps[2] = lm.normalTex >= 0 ? lm.normalScale : 0.0f;
        u.maps[3] = static_cast<float>(lm.role);
        mg.uniformBuf = ctx.createBuffer(&u, sizeof(u), WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst, "mat_ubo");

        WGPUTextureView bcV = mWhiteTex.view;
        WGPUTextureView sfV = mWhiteTex.view;
        WGPUTextureView nmV = mFlatNormalTex.view;
        WGPUTextureView lyV = mBlackTex.view;
        if (lm.role == MeshRole::BoardTop) {
            bcV = mTopBC.view; sfV = mTopSurf.view; nmV = mTopNorm.view; lyV = mTopLay.view;
        } else if (lm.role == MeshRole::BoardBot) {
            bcV = mBotBC.view; sfV = mBotSurf.view; nmV = mBotNorm.view; lyV = mBotLay.view;
        } else {
            if (lm.baseColorTex >= 0) bcV = mEmbeddedTextures[lm.baseColorTex].view;
            if (lm.mrTex >= 0) sfV = mEmbeddedTextures[lm.mrTex].view;
            if (lm.normalTex >= 0) nmV = mEmbeddedTextures[lm.normalTex].view;
        }

        WGPUBindGroupEntry e[5]{};
        e[0].binding = 0; e[0].buffer = mg.uniformBuf; e[0].size = sizeof(MatUboData);
        e[1].binding = 1; e[1].textureView = bcV;
        e[2].binding = 2; e[2].textureView = sfV;
        e[3].binding = 3; e[3].textureView = nmV;
        e[4].binding = 4; e[4].textureView = lyV;
        WGPUBindGroupDescriptor bgd{};
        bgd.layout = mMatBGL; bgd.entryCount = 5; bgd.entries = e;
        mg.bindGroup = wgpuDeviceCreateBindGroup(ctx.device, &bgd);
    }

    buildFloorShadowMap(ctx, false);
    mBvhFlipState = -1;
    mBvh = {};
    resetAccumulation();
    return true;
}

bool DeferredRenderer::pollBvh(const WgpuContext& ctx, bool flipBack) {
    if (mBvhFlipState == int(flipBack)) return true;
    if (mPending.valid()) {
        if (mPending.wait_for(std::chrono::seconds(0)) != std::future_status::ready)
            return false;
        if (mPendingFlip == int(flipBack)) {
            ensureBvhForFlip(ctx, flipBack);
            return true;
        }
        mPending.get();
    }
    mPendingFlip = int(flipBack);
    mPending = std::async(std::launch::async, [this, matrix = assemblyMatrix(flipBack)] {
        SceneBvh result;
        result.build(mScene, matrix);
        return result;
    });
    return false;
}

void DeferredRenderer::ensureBvhForFlip(const WgpuContext& ctx, bool flipBack) {
    int want = flipBack ? 1 : 0;
    if (mBvhFlipState == want) return;
    if (!mPtPipe) createTracePipeline(ctx);
    mBvhFlipState = want;
    if (mPending.valid() && mPendingFlip == want)
        mBvh = mPending.get();
    else
        mBvh.build(mScene, assemblyMatrix(flipBack));
    createBvhGpuBuffers(ctx);
}

void DeferredRenderer::createBvhGpuBuffers(const WgpuContext& ctx) {
    if (mBvhNodeBuf) { wgpuBufferRelease(mBvhNodeBuf); mBvhNodeBuf = nullptr; }
    if (mBvhTriBuf)  { wgpuBufferRelease(mBvhTriBuf);  mBvhTriBuf = nullptr; }
    if (mBvhTriTail) { wgpuBufferRelease(mBvhTriTail); mBvhTriTail = nullptr; }
    if (mBvhMatBuf)  { wgpuBufferRelease(mBvhMatBuf);  mBvhMatBuf = nullptr; }
    // The WebGPU storage binding limit can be smaller than a single board's
    // triangle array. Keep global BVH indices, splitting at a triangle boundary.
    WGPULimits limits{};
    wgpuDeviceGetLimits(ctx.device, &limits);
    const auto bytes = std::min<uint64_t>(limits.maxBufferSize, limits.maxStorageBufferBindingSize);
    const size_t capacity = bytes / sizeof(GpuBvhTri);
    if (mBvh.triangles.size() > 2 * capacity ||
        mBvh.nodes.size() > bytes / sizeof(GpuBvhNode) ||
        mBvh.materials.size() > bytes / sizeof(GpuBvhMat)) {
        std::cerr << "[sexcrandr] BVH exceeds device storage limits, retaining raster preview\n";
        rebuildPathTraceBindGroups(ctx);
        return;
    }
    if (!mBvh.nodes.empty()) {
        mBvhNodeBuf = ctx.createBuffer(mBvh.nodes.data(), mBvh.nodes.size() * sizeof(GpuBvhNode),
                                       WGPUBufferUsage_Storage, "bvh_nodes");
    }
    if (!mBvh.triangles.empty()) {
        const size_t count = std::min(mBvh.triangles.size(), capacity);
        mBvhTriBuf = ctx.createBuffer(mBvh.triangles.data(), count * sizeof(GpuBvhTri),
                                      WGPUBufferUsage_Storage, "bvh_tris");
        if (count < mBvh.triangles.size()) {
            mBvhTriTail = ctx.createBuffer(mBvh.triangles.data() + count,
                (mBvh.triangles.size() - count) * sizeof(GpuBvhTri),
                WGPUBufferUsage_Storage, "bvh_tris_tail");
        }
    }
    if (!mBvh.materials.empty()) {
        mBvhMatBuf = ctx.createBuffer(mBvh.materials.data(), mBvh.materials.size() * sizeof(GpuBvhMat),
                                      WGPUBufferUsage_Storage, "bvh_mats");
    }
    if (mWidth > 0 && mHeight > 0) rebuildPathTraceBindGroups(ctx);
}

void DeferredRenderer::loadHdriIfNeeded(const WgpuContext& ctx, const std::filesystem::path& hdrPath) {
    std::string p = hdrPath.string();
    if (p == mLoadedHdriPath) return;
    GpuTexture nextTex = ctx.loadHdrTexture(hdrPath);
    if (!nextTex.texture || !nextTex.view) return;
    GpuTexture prevTex = mHdriTex;
    mHdriTex = nextTex;
    mLoadedHdriPath = p;
    if (mWidth > 0 && mHeight > 0) {
        rebuildLightingBindGroup(ctx);
        rebuildPathTraceBindGroups(ctx);
    }
    prevTex.release();
    resetAccumulation();
}

void DeferredRenderer::createTargets(const WgpuContext& ctx, uint32_t w, uint32_t h) {
    mWidth = std::max(1u, w);
    mHeight = std::max(1u, h);
    for (int i = 0; i < 5; ++i) {
        mGBufRT[i].release();
        mGBufRT[i] = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_RGBA16Float, 0, "gbuf_rt");
    }
    mGBufDepth.release();
    mGBufDepth = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_Depth32Float, 0, "gbuf_depth");

    mHdrCurrent.release();
    mHdrCurrent = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_RGBA32Float,
                                         WGPUTextureUsage_StorageBinding, "hdr_cur");

    mAovAlbedoCur.release();
    mAovAlbedoCur = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_RGBA32Float,
                                           WGPUTextureUsage_StorageBinding, "aov_alb_cur");
    mAovNormalCur.release();
    mAovNormalCur = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_RGBA32Float,
                                           WGPUTextureUsage_StorageBinding, "aov_nrm_cur");

    for (int i = 0; i < 2; ++i) {
        mAccum[i].release();
        mAccum[i] = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_RGBA32Float,
                                           WGPUTextureUsage_CopySrc | WGPUTextureUsage_CopyDst, "hdr_accum");
        mAovAlbedoAccum[i].release();
        mAovAlbedoAccum[i] = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_RGBA32Float,
                                                    WGPUTextureUsage_CopySrc, "aov_alb_accum");
        mAovNormalAccum[i].release();
        mAovNormalAccum[i] = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_RGBA32Float,
                                                    WGPUTextureUsage_CopySrc, "aov_nrm_accum");
    }
    mHeadlessOut.release();
    mHeadlessOut = ctx.createRenderTarget(mWidth, mHeight, WGPUTextureFormat_RGBA8Unorm,
                                          WGPUTextureUsage_CopySrc, "headless_out");

    rebuildLightingBindGroup(ctx);
    rebuildAccumBindGroups(ctx);
    rebuildPathTraceBindGroups(ctx);
    resetAccumulation();
}

void DeferredRenderer::rebuildLightingBindGroup(const WgpuContext& ctx) {
    if (mLightBG) { wgpuBindGroupRelease(mLightBG); mLightBG = nullptr; }
    WGPUBindGroupEntry le[12]{};
    le[0].binding = 0; le[0].buffer = mLightUbo; le[0].size = sizeof(LightUboData);
    le[1].binding = 1; le[1].sampler = mLinearSampler;
    le[2].binding = 2; le[2].sampler = mClampSampler;
    for (int i = 0; i < 5; ++i) {
        le[3 + i].binding = static_cast<uint32_t>(3 + i);
        le[3 + i].textureView = mGBufRT[i].view;
    }
    le[8].binding = 8;   le[8].textureView = mGBufDepth.view;
    le[9].binding = 9;   le[9].textureView = mShadowDepth.view;
    le[10].binding = 10; le[10].textureView = mHdriTex.view;
    le[11].binding = 11; le[11].textureView = mRtIndirect.view;
    WGPUBindGroupDescriptor lbgd{};
    lbgd.layout = mLightBGL; lbgd.entryCount = 12; lbgd.entries = le;
    mLightBG = wgpuDeviceCreateBindGroup(ctx.device, &lbgd);
}

void DeferredRenderer::rebuildAccumBindGroups(const WgpuContext& ctx) {
    for (int i = 0; i < 2; ++i) {
        if (mAccumBG[i]) { wgpuBindGroupRelease(mAccumBG[i]); mAccumBG[i] = nullptr; }
        if (mAovAlbedoAccumBG[i]) { wgpuBindGroupRelease(mAovAlbedoAccumBG[i]); mAovAlbedoAccumBG[i] = nullptr; }
        if (mAovNormalAccumBG[i]) { wgpuBindGroupRelease(mAovNormalAccumBG[i]); mAovNormalAccumBG[i] = nullptr; }
        if (mTonemapBG[i]) { wgpuBindGroupRelease(mTonemapBG[i]); mTonemapBG[i] = nullptr; }

        auto makeAccum = [&](WGPUTextureView curView, WGPUTextureView histView) {
            WGPUBindGroupEntry ae[5]{};
            ae[0].binding = 0; ae[0].buffer = mPostUbo; ae[0].size = sizeof(PostUboData);
            ae[1].binding = 1; ae[1].sampler = mClampSampler;
            ae[2].binding = 2; ae[2].textureView = curView;
            ae[3].binding = 3; ae[3].textureView = histView;
            ae[4].binding = 4; ae[4].textureView = mGBufDepth.view;
            WGPUBindGroupDescriptor abgd{};
            abgd.layout = mPostBGL; abgd.entryCount = 5; abgd.entries = ae;
            return wgpuDeviceCreateBindGroup(ctx.device, &abgd);
        };

        mAccumBG[i] = makeAccum(mHdrCurrent.view, mAccum[1 - i].view);
        mAovAlbedoAccumBG[i] = makeAccum(mAovAlbedoCur.view, mAovAlbedoAccum[1 - i].view);
        mAovNormalAccumBG[i] = makeAccum(mAovNormalCur.view, mAovNormalAccum[1 - i].view);

        // Tonemap pass reads mAccum[i] (as tCurrent)
        WGPUBindGroupEntry te[5]{};
        te[0].binding = 0; te[0].buffer = mPostUbo; te[0].size = sizeof(PostUboData);
        te[1].binding = 1; te[1].sampler = mClampSampler;
        te[2].binding = 2; te[2].textureView = mAccum[i].view;
        te[3].binding = 3; te[3].textureView = mAccum[1 - i].view;
        te[4].binding = 4; te[4].textureView = mGBufDepth.view;
        WGPUBindGroupDescriptor tbgd{};
        tbgd.layout = mPostBGL; tbgd.entryCount = 5; tbgd.entries = te;
        mTonemapBG[i] = wgpuDeviceCreateBindGroup(ctx.device, &tbgd);
    }
}

void DeferredRenderer::rebuildPathTraceBindGroups(const WgpuContext& ctx) {
    if (mPtBG0) { wgpuBindGroupRelease(mPtBG0); mPtBG0 = nullptr; }
    if (mPtBG1) { wgpuBindGroupRelease(mPtBG1); mPtBG1 = nullptr; }
    if (!mPtPipe || !mPtBGL0 || !mPtBGL1 || !mBvhNodeBuf || !mBvhTriBuf || !mBvhMatBuf ||
        !mGBufDepth.view || !mHdrCurrent.view) {
        return;
    }

    WGPUBindGroupEntry e0[17]{};
    e0[0].binding = 0; e0[0].buffer = mPtUbo; e0[0].size = sizeof(PathTraceUboData);
    e0[1].binding = 1; e0[1].sampler = mLinearSampler;
    e0[2].binding = 2; e0[2].buffer = mBvhNodeBuf; e0[2].size = WGPU_WHOLE_SIZE;
    e0[3].binding = 3; e0[3].buffer = mBvhTriBuf;  e0[3].size = WGPU_WHOLE_SIZE;
    e0[4].binding = 4; e0[4].buffer = mBvhMatBuf;  e0[4].size = WGPU_WHOLE_SIZE;
    for (int i = 0; i < 5; ++i) {
        e0[5 + i].binding = static_cast<uint32_t>(5 + i);
        e0[5 + i].textureView = mGBufRT[i].view;
    }
    e0[10].binding = 10; e0[10].textureView = mGBufDepth.view;
    e0[11].binding = 11; e0[11].textureView = mHdriTex.view;
    e0[12].binding = 12; e0[12].textureView = mTopBC.view ? mTopBC.view : mWhiteTex.view;
    e0[13].binding = 13; e0[13].textureView = mBotBC.view ? mBotBC.view : mWhiteTex.view;
    e0[14].binding = 14; e0[14].textureView = mTopSurf.view;
    e0[15].binding = 15; e0[15].textureView = mBotSurf.view;
    // A small scene aliases the first read-only binding without extra allocation.
    e0[16].binding = 16; e0[16].buffer = mBvhTriTail ? mBvhTriTail : mBvhTriBuf;
    e0[16].size = WGPU_WHOLE_SIZE;
    WGPUBindGroupDescriptor bgd0{};
    bgd0.layout = mPtBGL0; bgd0.entryCount = 17; bgd0.entries = e0;
    mPtBG0 = wgpuDeviceCreateBindGroup(ctx.device, &bgd0);

    WGPUBindGroupEntry e1[3]{};
    e1[0].binding = 0; e1[0].textureView = mHdrCurrent.view;
    e1[1].binding = 1; e1[1].textureView = mAovAlbedoCur.view;
    e1[2].binding = 2; e1[2].textureView = mAovNormalCur.view;
    WGPUBindGroupDescriptor bgd1{};
    bgd1.layout = mPtBGL1; bgd1.entryCount = 3; bgd1.entries = e1;
    mPtBG1 = wgpuDeviceCreateBindGroup(ctx.device, &bgd1);
}

void DeferredRenderer::resize(const WgpuContext& ctx, uint32_t w, uint32_t h) {
    if (w == mWidth && h == mHeight && mGBufDepth.texture != nullptr) return;
    createTargets(ctx, w, h);
}

float DeferredRenderer::computeAutofocusDistance(const CameraState& cam, const RenderSettings& rs,
                                                 uint32_t w, uint32_t h) const {
    (void)w; (void)h;
    const float yaw = cam.yawDeg * kDeg2Rad;
    const float pitch = std::clamp(cam.pitchDeg, -89.9f, 89.9f) * kDeg2Rad;
    Vec3 eye = cam.targetOffset + Vec3{
        cam.distanceM * std::cos(pitch) * std::sin(yaw),
        cam.distanceM * std::sin(pitch),
        cam.distanceM * std::cos(pitch) * std::cos(yaw),
    };
    Vec3 fwd = normalize(cam.targetOffset - eye);
    // Lock focus to the PCB plane even if a tall part crosses the optical axis.
    const float topY = topPlaneY(rs.flipBack);
    if (fwd.y < -0.08f) {
        float tPlane = (topY - eye.y) / fwd.y;
        if (tPlane > 0.01f && tPlane < 2.0f * cam.distanceM) return tPlane;
    }
    return std::max(0.01f, cam.distanceM);
}

void DeferredRenderer::renderSample(const WgpuContext& ctx, const CameraState& cam, const RenderSettings& rs,
                                    WGPUTextureView targetView, bool runTonemap) {
    if (mWidth == 0 || mHeight == 0) return;
    if (rs.pathtrace || rs.rtIndirect) ensureBvhForFlip(ctx, rs.flipBack);

    const uint32_t sampleIdx = mSampleCount + 1;
    const float aspect = static_cast<float>(mWidth) / static_cast<float>(std::max(1u, mHeight));
    const float focalMm = cam.focalLengthMm * std::min(1.0f, aspect / 1.5f);
    const float fovyRad = 2.0f * std::atan(12.0f / std::max(1.0f, focalMm));

    const float yaw = cam.yawDeg * kDeg2Rad;
    const float pitch = std::clamp(cam.pitchDeg, -89.9f, 89.9f) * kDeg2Rad;
    Vec3 baseEye = cam.targetOffset + Vec3{
        cam.distanceM * std::cos(pitch) * std::sin(yaw),
        cam.distanceM * std::sin(pitch),
        cam.distanceM * std::cos(pitch) * std::cos(yaw),
    };
    Vec3 baseUp{-std::sin(yaw) * std::sin(pitch), std::cos(pitch), -std::cos(yaw) * std::sin(pitch)};
    Vec3 fwd = normalize(cam.targetOffset - baseEye);
    Vec3 right = normalize(cross(fwd, baseUp));
    const float roll = cam.rollDeg * kDeg2Rad;
    right = right * std::cos(roll) + baseUp * std::sin(roll);
    Vec3 up = cross(right, fwd);

    // Subpixel Halton AA + planar-focus 8-blade thin-lens macro DoF
    float jx = 0.0f, jy = 0.0f;
    Vec3 eye = baseEye;
    Vec3 target = cam.targetOffset;
    if (sampleIdx > 1) {
        jx = static_cast<float>((halton(static_cast<int>(sampleIdx), 2) - 0.5) * (2.0 / mWidth));
        jy = static_cast<float>((halton(static_cast<int>(sampleIdx), 3) - 0.5) * (2.0 / mHeight));
    }
    const float focusDist = std::max(0.01f, (cam.autoFocus
        ? computeAutofocusDistance(cam, rs, mWidth, mHeight) : cam.focusDistanceM) + cam.focusOffsetMm * 0.001f);
    const float fstop = std::clamp(cam.fstop, 1.4f, 32.0f);
    const float lensRadiusM = 0.5f * (focalMm * 0.001f) / fstop;
    if (cam.dofEnabled && !cam.ortho && (sampleIdx > 1 || !rs.realtime)) {
        auto [ax, ay] = aperturePoint8Blade(static_cast<int>(sampleIdx));
        float ox = ax * lensRadiusM;
        float oy = ay * lensRadiusM;
        // True planar thin-lens shift: translate camera parallel to film plane & shear projection
        // so the plane at Z = focusDist stays rigidly stationary across all lens samples.
        eye = baseEye + right * ox + up * oy;
        target = cam.targetOffset + right * ox + up * oy;
        const float halfH = focusDist * std::tan(fovyRad * 0.5f);
        const float halfW = halfH * aspect;
        jx -= ox / std::max(1e-5f, halfW);
        jy -= oy / std::max(1e-5f, halfH);
    }

    const float zNear = std::max(0.002f, cam.distanceM * 0.02f);
    const float zFar = std::max(5.0f, cam.distanceM * 25.0f);
    Mat4 view = Mat4::lookAt(eye, target, up);
    Mat4 proj;
    if (cam.ortho) {
        float hh = cam.distanceM * 12.0f / std::max(1.0f, focalMm);
        proj = Mat4::orthoWGPU(-hh * aspect, hh * aspect, -hh, hh, zNear, zFar);
        // Orthographic clip w is one. Apply Halton offsets as translations
        // so each accumulated sample covers a different subpixel.
        proj.m[12] -= jx;
        proj.m[13] -= jy;
    } else {
        proj = Mat4::perspectiveWGPU(fovyRad, aspect, zNear, zFar, jx, jy);
    }
    Mat4 vp = proj * view;
    Mat4 invVp = inverseMat4(vp);
    Mat4 model = assemblyMatrix(rs.flipBack);

    // Orient the rectangular area lights and the jittered shadow camera.
    const float envRot = rs.envRotationDeg * kDeg2Rad;
    auto rotY = [&](Vec3 v) {
        float c = std::cos(envRot), s = std::sin(envRot);
        return Vec3{c * v.x - s * v.z, v.y, s * v.x + c * v.z};
    };
    const float boardDiag = 0.001f * std::hypot(mManifest.boardSizeX_mm, mManifest.boardSizeZ_mm);
    const float topY = topPlaneY(rs.flipBack);
    LightUboData lu{};
    // cycles_studio.py: distance and full panel dimensions in board diagonals.
    // Integrating max(0, 1 - tan(theta)/tan(beta)) over projected solid
    // angle gives pi * (1 - beta/tan(beta)), beta = half spread.
    auto panel = [&](int index, float azimuth, float elevation, float dist, float width,
                     float height, float irradiance, Vec3 tint, float spread) {
        const float az = azimuth * kDeg2Rad, el = elevation * kDeg2Rad;
        const float beta = spread * 0.5f * kDeg2Rad;
        Vec3 center = rotY({std::sin(az) * std::cos(el), std::sin(el), std::cos(az) * std::cos(el)})
                      * (dist * boardDiag);
        Vec3 axis = normalize(center - Vec3{0, topY, 0});
        Vec3 horizontal = normalize(cross({0, 1, 0}, axis));
        // Normalize the UI's default key and environment levels to unity.
        float gain = index == 0 ? rs.keyIntensity / 1.95f : rs.envIntensity / 0.6f;
        float flux = gain * irradiance * dist * dist * std::sin(beta) * std::sin(beta);
        Vec3 emission = tint * (flux / (width * height * (1.0f - beta / std::tan(beta))));
        auto set = [](float* dst, Vec3 v, float w) {
            dst[0] = v.x; dst[1] = v.y; dst[2] = v.z; dst[3] = w;
        };
        auto& light = lu.panels[index];
        set(light.center, center, 1.0f / std::tan(beta));
        set(light.right, horizontal, width * boardDiag * 0.5f);
        set(light.up, cross(axis, horizontal), height * boardDiag * 0.5f);
        set(light.normal, axis * -1.0f, width * height * boardDiag * boardDiag);
        set(light.radiance, emission, 0.0f);
        return axis;
    };
    // Linear tints correspond to the key, rim, overhead and fill lamp temperatures.
    Vec3 keyBaseDir = panel(0, -42, 38, 2.2f, 1.45f, 1.05f, 2.45f, {1, 0.83613f, 0.70934f}, 70);
    panel(1, 118, 25, 2.1f, 2.20f, 0.42f, 1.75f, {0.89303f, 0.88907f, 1}, 56);
    panel(2, -12, 74, 2.4f, 1.45f, 0.45f, 0.72f, {1, 0.92284f, 0.84558f}, 76);
    panel(3, 60, 28, 2.4f, 1.65f, 1.10f, 0.38f, {0.74797f, 0.80400f, 1}, 86);
    Vec3 keyDir = keyBaseDir;
    if (sampleIdx > 1) {
        // Jitter shadow ray across the physical Key softbox aperture for true penumbra softness
        Vec3 kR = normalize(cross(keyBaseDir, {0, 1, 0}));
        Vec3 kU = cross(kR, keyBaseDir);
        float su = static_cast<float>(halton(static_cast<int>(sampleIdx) + 7, 5) - 0.5) * (1.45f / 2.2f);
        float sv = static_cast<float>(halton(static_cast<int>(sampleIdx) + 11, 7) - 0.5) * (1.05f / 2.2f);
        keyDir = normalize(keyBaseDir + kR * su + kU * sv);
    }
    const float shHalf = std::max(0.04f, boardDiag * 0.85f);
    Vec3 lightEye = keyDir * (boardDiag * 2.5f + 0.15f);
    Mat4 lightView = Mat4::lookAt(lightEye, {0, 0, 0}, {0, 1, 0});
    Mat4 lightProj = Mat4::orthoWGPU(-shHalf, shHalf, -shHalf, shHalf, 0.01f, boardDiag * 5.0f + 0.5f);
    Mat4 lightVP = lightProj * lightView;

    // Upload Shadow UBO
    ShadowUboData su{};
    std::memcpy(su.lightVP, lightVP.m, sizeof(su.lightVP));
    std::memcpy(su.model, model.m, sizeof(su.model));
    su.clipMin[0] = rs.clipMin.x; su.clipMin[1] = rs.clipMin.y; su.clipMin[2] = rs.clipMin.z;
    su.clipMax[0] = rs.clipMax.x; su.clipMax[1] = rs.clipMax.y; su.clipMax[2] = rs.clipMax.z;
    wgpuQueueWriteBuffer(ctx.queue, mShadowUbo, 0, &su, sizeof(su));

    // Cutting mat geometry parameters (identical to Filament main.cpp!)
    const float bxM = mManifest.boardSizeX_mm * 0.001f;
    const float bzM = mManifest.boardSizeZ_mm * 0.001f;
    const float matStepM = boardDiag < 0.035f ? 0.005f : (boardDiag > 0.34f ? 0.020f : 0.010f);
    const float gridHalfX = std::max(matStepM * 5.0f, std::ceil((bxM * 0.5f + std::max(matStepM * 1.8f, boardDiag * 0.24f)) / matStepM) * matStepM);
    const float gridHalfZ = std::max(matStepM * 4.0f, std::ceil((bzM * 0.5f + std::max(matStepM * 1.6f, boardDiag * 0.22f)) / matStepM) * matStepM);
    const float matOuterR = std::hypot(gridHalfX + matStepM, gridHalfZ + matStepM);
    const float logoW = std::clamp(boardDiag * 0.235f, matStepM * 1.5f, gridHalfX * 0.70f);
    const float logoH = logoW * 0.25f;
    const float logoX0 = -bxM * 0.34f;
    const float logoZ0 = bzM * 0.50f + std::max(0.0018f, boardDiag * 0.014f);
    const float shadowSpan = std::max(0.08f, boardDiag * 2.2f);
    const bool isLight = rs.bgMode == 1;

    // Upload Frame UBO
    FrameUboData fu{};
    std::memcpy(fu.viewProj, vp.m, sizeof(fu.viewProj));
    std::memcpy(fu.invViewProj, invVp.m, sizeof(fu.invViewProj));
    std::memcpy(fu.model, model.m, sizeof(fu.model));
    fu.cameraPos[0] = eye.x; fu.cameraPos[1] = eye.y; fu.cameraPos[2] = eye.z; fu.cameraPos[3] = topY;
    fu.clipMin[0] = rs.clipMin.x; fu.clipMin[1] = rs.clipMin.y; fu.clipMin[2] = rs.clipMin.z;
    fu.clipMax[0] = rs.clipMax.x; fu.clipMax[1] = rs.clipMax.y; fu.clipMax[2] = rs.clipMax.z;
    fu.boardParams[0] = rs.maskOpacity;
    fu.boardParams[1] = rs.showSilkscreen ? 1.0f : 0.0f;
    fu.boardParams[2] = rs.showCopperOnly ? 1.0f : 0.0f;
    fu.boardParams[3] = rs.bakedAO;
    fu.boardParams2[0] = rs.normalStrength;
    fu.boardParams2[1] = rs.clearCoatScale;
    fu.boardParams2[2] = rs.roughnessScale;
    fu.boardParams2[3] = rs.chromePreview ? 1.0f : 0.0f;
    fu.maskTint[0] = rs.maskTint.x; fu.maskTint[1] = rs.maskTint.y; fu.maskTint[2] = rs.maskTint.z;
    fu.maskTint[3] = rs.hasCustomTint ? 1.0f : 0.0f;
    fu.maskBare[0] = rs.maskBare.x; fu.maskBare[1] = rs.maskBare.y; fu.maskBare[2] = rs.maskBare.z;
    fu.maskBare[3] = isLight ? 1.0f : 0.0f;
    fu.floorParams[0] = 1.0f / shadowSpan;
    fu.floorParams[1] = matOuterR * 0.72f;
    fu.floorParams[2] = matOuterR * 1.65f;
    fu.floorParams[3] = isLight ? 0.58f : 0.42f;
    fu.matParams[0] = gridHalfX;
    fu.matParams[1] = gridHalfZ;
    fu.matParams[2] = matStepM;
    fu.matParams[3] = rs.showMat ? (rs.hdriIndex > 0 ? 2.0f : 1.0f) : 0.0f;
    fu.matLogoRect[0] = logoX0;
    fu.matLogoRect[1] = logoZ0;
    fu.matLogoRect[2] = 1.0f / std::max(1e-4f, logoW);
    fu.matLogoRect[3] = 1.0f / std::max(1e-4f, logoH);
    if (isLight) {
        fu.deskColor[0] = 0.56f; fu.deskColor[1] = 0.57f; fu.deskColor[2] = 0.59f;
    } else {
        fu.deskColor[0] = 0.011f; fu.deskColor[1] = 0.012f; fu.deskColor[2] = 0.015f;
    }
    fu.deskColor[3] = boardDiag;
    wgpuQueueWriteBuffer(ctx.queue, mFrameUbo, 0, &fu, sizeof(fu));

    // Upload Lighting UBO
    std::memcpy(lu.viewProj, vp.m, sizeof(lu.viewProj));
    std::memcpy(lu.invViewProj, invVp.m, sizeof(lu.invViewProj));
    std::memcpy(lu.lightVP, lightVP.m, sizeof(lu.lightVP));
    lu.cameraPos[0] = eye.x; lu.cameraPos[1] = eye.y; lu.cameraPos[2] = eye.z; lu.cameraPos[3] = topY;
    lu.studio[0] = 1.0f / std::max(0.02f, boardDiag);
    lu.studio[1] = topY;
    lu.studio[2] = 1.0f; // scene-linear radiance; exposure applied cleanly in tonemap pass
    lu.studio[3] = envRot;
    lu.lightParams[0] = rs.keyIntensity;
    lu.lightParams[1] = rs.envIntensity;
    lu.lightParams[2] = isLight ? 1.0f : 0.0f;
    lu.lightParams[3] = rs.hdriIndex > 0 ? 1.0f : 0.0f;
    lu.screenParams[0] = static_cast<float>(mWidth);
    lu.screenParams[1] = static_cast<float>(mHeight);
    lu.screenParams[2] = static_cast<float>(sampleIdx);
    lu.screenParams[3] = rs.rtIndirect ? 1.0f : 0.0f;
    lu.keyDir[0] = keyDir.x; lu.keyDir[1] = keyDir.y; lu.keyDir[2] = keyDir.z;
    lu.keyDir[3] = 1.5f * (2.0f * shHalf / kShadowSize);
    if (rs.bgMode == 2) {
        lu.bgParams[0] = 0.22f; lu.bgParams[1] = 0.31f; lu.bgParams[2] = 0.48f;
    } else if (isLight) {
        lu.bgParams[0] = 0.62f; lu.bgParams[1] = 0.64f; lu.bgParams[2] = 0.67f;
    } else {
        lu.bgParams[0] = 0.006f; lu.bgParams[1] = 0.007f; lu.bgParams[2] = 0.010f;
    }
    lu.bgParams[3] = rs.bgMode == 3 ? 1.0f : (rs.bgMode == 2 ? -1.0f : 0.0f);
    wgpuQueueWriteBuffer(ctx.queue, mLightUbo, 0, &lu, sizeof(lu));

    // Upload Stage 2 Path Tracer UBO when ray tracing or path tracing is active
    const bool useRayTracing = (rs.pathtrace || rs.rtIndirect) && mPtPipe && mPtBG0 && mPtBG1;
    if (useRayTracing) {
        PathTraceUboData ptu{};
        std::memcpy(ptu.panels, lu.panels, sizeof(lu.panels));
        std::memcpy(ptu.invViewProj, invVp.m, sizeof(ptu.invViewProj));
        ptu.cameraPos[0] = eye.x; ptu.cameraPos[1] = eye.y; ptu.cameraPos[2] = eye.z; ptu.cameraPos[3] = topY;
        ptu.studio[0] = std::max(0.02f, boardDiag);
        ptu.studio[1] = envRot;
        ptu.studio[2] = 1.0f;
        ptu.studio[3] = rs.pathtrace ? 4.0f : 2.0f;
        ptu.lightParams[0] = rs.keyIntensity;
        ptu.lightParams[1] = rs.envIntensity;
        ptu.lightParams[2] = isLight ? 1.0f : 0.0f;
        ptu.lightParams[3] = rs.hdriIndex > 0 ? 1.0f : 0.0f;
        ptu.screenInfo[0] = static_cast<float>(mWidth);
        ptu.screenInfo[1] = static_cast<float>(mHeight);
        ptu.screenInfo[2] = static_cast<float>(sampleIdx);
        ptu.screenInfo[3] = static_cast<float>(mBvh.nodes.size());
        ptu.bgParams[0] = lu.bgParams[0]; ptu.bgParams[1] = lu.bgParams[1];
        ptu.bgParams[2] = lu.bgParams[2]; ptu.bgParams[3] = lu.bgParams[3];
        ptu.matTint[0] = rs.maskTint.x; ptu.matTint[1] = rs.maskTint.y;
        ptu.matTint[2] = rs.maskTint.z; ptu.matTint[3] = rs.hasCustomTint ? 1.0f : 0.0f;
        std::copy_n(fu.deskColor, 3, ptu.floorInfo);
        if (!isLight && !rs.showMat) {
            ptu.floorInfo[0] = 0.0038f; ptu.floorInfo[1] = 0.0044f; ptu.floorInfo[2] = 0.0056f;
        }
        ptu.floorInfo[3] = rs.showMat ? 1.0f : 0.0f;
        std::copy_n(fu.clipMin, 4, ptu.clipMin);
        std::copy_n(fu.clipMax, 4, ptu.clipMax);
        wgpuQueueWriteBuffer(ctx.queue, mPtUbo, 0, &ptu, sizeof(ptu));
    }

    // Upload Post UBO
    const int writeAccum = mAccumIndex;
    mAccumIndex = 1 - mAccumIndex;
    mSampleCount = sampleIdx;

    PostUboData pu{};
    pu.sampleIndex = static_cast<float>(sampleIdx);
    pu.exposure = rs.exposure;
    pu.bloomAmount = rs.bloomAmount;
    pu.vignette = rs.vignette;
    pu.toneMode = static_cast<float>(rs.toneMode);
    pu.width = static_cast<float>(mWidth);
    pu.height = static_cast<float>(mHeight);
    pu.filterMode = useRayTracing ? 0.0f : (rs.realtime ? 1.0f : 2.0f);
    if (cam.dofEnabled && !cam.ortho) {
        // The jittered lens projects to R * focalPixels * (1/z - 1/focus).
        // Perspective depth is affine in reciprocal view distance.
        const float scale = lensRadiusM * focalMm * mHeight / 24.0f;
        pu.coc[0] = scale * (1.0f / zFar - 1.0f / zNear);
        pu.coc[1] = scale * (1.0f / zNear - 1.0f / focusDist);
    }
    wgpuQueueWriteBuffer(ctx.queue, mPostUbo, 0, &pu, sizeof(pu));

    WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(ctx.device, nullptr);

    // --- Pass 1: Shadow Map (skipped in Stage 2 ray-traced mode!) ---
    if (!useRayTracing) {
        WGPURenderPassDepthStencilAttachment ds{};
        ds.view = mShadowDepth.view;
        ds.depthLoadOp = WGPULoadOp_Clear;
        ds.depthStoreOp = WGPUStoreOp_Store;
        ds.depthClearValue = 1.0f;
        WGPURenderPassDescriptor rpd{};
        rpd.depthStencilAttachment = &ds;
        WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
        wgpuRenderPassEncoderSetPipeline(pass, mShadowPipe);
        wgpuRenderPassEncoderSetBindGroup(pass, 0, mShadowBG, 0, nullptr);
        wgpuRenderPassEncoderSetVertexBuffer(pass, 0, mVertexBuf, 0, WGPU_WHOLE_SIZE);
        wgpuRenderPassEncoderSetIndexBuffer(pass, mIndexBuf, WGPUIndexFormat_Uint32, 0, WGPU_WHOLE_SIZE);
        for (const auto& sm : mScene.submeshes) {
            if (sm.role == MeshRole::BoardTop || sm.role == MeshRole::BoardBot || sm.role == MeshRole::BoardEdge) {
                if (!rs.showBoard) continue;
            } else if (sm.role == MeshRole::Component && !rs.showComponents) continue;
            else if (sm.role == MeshRole::Solder && !rs.showSolder) continue;
            wgpuRenderPassEncoderDrawIndexed(pass, sm.indexCount, 1, sm.firstIndex, 0, 0);
        }
        wgpuRenderPassEncoderEnd(pass);
        wgpuRenderPassEncoderRelease(pass);
    }

    // --- Pass 2: Deferred G-Buffer (5 MRTs + Depth) ---
    {
        WGPURenderPassColorAttachment ca[5]{};
        for (int i = 0; i < 5; ++i) {
            ca[i].view = mGBufRT[i].view;
            ca[i].depthSlice = WGPU_DEPTH_SLICE_UNDEFINED;
            ca[i].loadOp = WGPULoadOp_Clear;
            ca[i].storeOp = WGPUStoreOp_Store;
            ca[i].clearValue = {0, 0, 0, 0};
        }
        WGPURenderPassDepthStencilAttachment ds{};
        ds.view = mGBufDepth.view;
        ds.depthLoadOp = WGPULoadOp_Clear;
        ds.depthStoreOp = WGPUStoreOp_Store;
        ds.depthClearValue = 1.0f;

        WGPURenderPassDescriptor rpd{};
        rpd.colorAttachmentCount = 5;
        rpd.colorAttachments = ca;
        rpd.depthStencilAttachment = &ds;

        WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
        wgpuRenderPassEncoderSetPipeline(pass, mGBufPipe);
        wgpuRenderPassEncoderSetBindGroup(pass, 0, mFrameBG, 0, nullptr);

        // Draw studio desk / cutting mat
        if (rs.bgMode < 2) {
            wgpuRenderPassEncoderSetBindGroup(pass, 1, mSlateMatBG, 0, nullptr);
            wgpuRenderPassEncoderSetVertexBuffer(pass, 0, mSlateVertexBuf, 0, WGPU_WHOLE_SIZE);
            wgpuRenderPassEncoderSetIndexBuffer(pass, mSlateIndexBuf, WGPUIndexFormat_Uint32, 0, WGPU_WHOLE_SIZE);
            wgpuRenderPassEncoderDrawIndexed(pass, 6, 1, 0, 0, 0);
        }

        // Draw PCB + components + solder
        wgpuRenderPassEncoderSetVertexBuffer(pass, 0, mVertexBuf, 0, WGPU_WHOLE_SIZE);
        wgpuRenderPassEncoderSetIndexBuffer(pass, mIndexBuf, WGPUIndexFormat_Uint32, 0, WGPU_WHOLE_SIZE);
        for (const auto& sm : mScene.submeshes) {
            if (sm.role == MeshRole::BoardTop || sm.role == MeshRole::BoardBot || sm.role == MeshRole::BoardEdge) {
                if (!rs.showBoard) continue;
            } else if (sm.role == MeshRole::Component && !rs.showComponents) continue;
            else if (sm.role == MeshRole::Solder && !rs.showSolder) continue;
            wgpuRenderPassEncoderSetBindGroup(pass, 1, mMaterialsGpu[sm.materialIndex].bindGroup, 0, nullptr);
            wgpuRenderPassEncoderDrawIndexed(pass, sm.indexCount, 1, sm.firstIndex, 0, 0);
        }
        wgpuRenderPassEncoderEnd(pass);
        wgpuRenderPassEncoderRelease(pass);
    }

    // --- Pass 3: Stage 2 GPU Compute Path Tracer / RT GI OR Stage 1 Deferred Lighting ---
    if (useRayTracing) {
        WGPUComputePassEncoder cpass = wgpuCommandEncoderBeginComputePass(enc, nullptr);
        wgpuComputePassEncoderSetPipeline(cpass, mPtPipe);
        wgpuComputePassEncoderSetBindGroup(cpass, 0, mPtBG0, 0, nullptr);
        wgpuComputePassEncoderSetBindGroup(cpass, 1, mPtBG1, 0, nullptr);
        wgpuComputePassEncoderDispatchWorkgroups(cpass, (mWidth + 7u) / 8u, (mHeight + 7u) / 8u, 1u);
        wgpuComputePassEncoderEnd(cpass);
        wgpuComputePassEncoderRelease(cpass);
    } else {
        WGPURenderPassColorAttachment ca{};
        ca.view = mHdrCurrent.view;
        ca.depthSlice = WGPU_DEPTH_SLICE_UNDEFINED;
        ca.loadOp = WGPULoadOp_Clear;
        ca.storeOp = WGPUStoreOp_Store;
        WGPURenderPassDescriptor rpd{};
        rpd.colorAttachmentCount = 1; rpd.colorAttachments = &ca;
        WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
        wgpuRenderPassEncoderSetPipeline(pass, mLightPipe);
        wgpuRenderPassEncoderSetBindGroup(pass, 0, mLightBG, 0, nullptr);
        wgpuRenderPassEncoderDraw(pass, 3, 1, 0, 0);
        wgpuRenderPassEncoderEnd(pass);
        wgpuRenderPassEncoderRelease(pass);
    }

    // --- Pass 4: Progressive HDR Accumulation (+ Temporally-Aligned OIDN AOV Accumulation) ---
    auto runAccumPass = [&](WGPUTextureView dstView, WGPUBindGroup bg) {
        WGPURenderPassColorAttachment ca{};
        ca.view = dstView;
        ca.depthSlice = WGPU_DEPTH_SLICE_UNDEFINED;
        ca.loadOp = WGPULoadOp_Clear;
        ca.storeOp = WGPUStoreOp_Store;
        WGPURenderPassDescriptor rpd{};
        rpd.colorAttachmentCount = 1; rpd.colorAttachments = &ca;
        WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
        wgpuRenderPassEncoderSetPipeline(pass, mAccumPipe);
        wgpuRenderPassEncoderSetBindGroup(pass, 0, bg, 0, nullptr);
        wgpuRenderPassEncoderDraw(pass, 3, 1, 0, 0);
        wgpuRenderPassEncoderEnd(pass);
        wgpuRenderPassEncoderRelease(pass);
    };
    runAccumPass(mAccum[writeAccum].view, mAccumBG[writeAccum]);
    if (useRayTracing && rs.useOidn) {
        runAccumPass(mAovAlbedoAccum[writeAccum].view, mAovAlbedoAccumBG[writeAccum]);
        runAccumPass(mAovNormalAccum[writeAccum].view, mAovNormalAccumBG[writeAccum]);
    }

    // --- Pass 5: Optical Bloom + Blender 5 AgX Tonemap ---
    if (runTonemap && targetView) {
        WGPURenderPassColorAttachment ca{};
        ca.view = targetView;
        ca.depthSlice = WGPU_DEPTH_SLICE_UNDEFINED;
        ca.loadOp = WGPULoadOp_Clear;
        ca.storeOp = WGPUStoreOp_Store;
        WGPURenderPassDescriptor rpd{};
        rpd.colorAttachmentCount = 1; rpd.colorAttachments = &ca;
        WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
        bool isHeadless = (targetView == mHeadlessOut.view);
        wgpuRenderPassEncoderSetPipeline(pass, isHeadless ? mTonemapRgba8Pipe : mTonemapDisplayPipe);
        wgpuRenderPassEncoderSetBindGroup(pass, 0, mTonemapBG[writeAccum], 0, nullptr);
        wgpuRenderPassEncoderDraw(pass, 3, 1, 0, 0);
        wgpuRenderPassEncoderEnd(pass);
        wgpuRenderPassEncoderRelease(pass);
    }

    WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, nullptr);
    wgpuQueueSubmit(ctx.queue, 1, &cb);
    wgpuCommandBufferRelease(cb);
    wgpuCommandEncoderRelease(enc);
}

void DeferredRenderer::presentAccumulated(const WgpuContext& ctx, WGPUTextureView targetView) {
    if (!targetView || mSampleCount == 0) return;
    const int lastAccum = 1 - mAccumIndex;
    if (!mTonemapBG[lastAccum]) return;
    WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(ctx.device, nullptr);
    WGPURenderPassColorAttachment ca{};
    ca.view = targetView;
    ca.depthSlice = WGPU_DEPTH_SLICE_UNDEFINED;
    ca.loadOp = WGPULoadOp_Clear;
    ca.storeOp = WGPUStoreOp_Store;
    WGPURenderPassDescriptor rpd{};
    rpd.colorAttachmentCount = 1;
    rpd.colorAttachments = &ca;
    WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
    wgpuRenderPassEncoderSetPipeline(pass, mTonemapDisplayPipe);
    wgpuRenderPassEncoderSetBindGroup(pass, 0, mTonemapBG[lastAccum], 0, nullptr);
    wgpuRenderPassEncoderDraw(pass, 3, 1, 0, 0);
    wgpuRenderPassEncoderEnd(pass);
    wgpuRenderPassEncoderRelease(pass);
    WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, nullptr);
    wgpuQueueSubmit(ctx.queue, 1, &cb);
    wgpuCommandBufferRelease(cb);
    wgpuCommandEncoderRelease(enc);
}

bool DeferredRenderer::denoiseAccumulated(const WgpuContext& ctx, int* outElapsedMs) {
    if (mWidth == 0 || mHeight == 0 || mSampleCount == 0) return false;
    wgpuDevicePoll(ctx.device, true, nullptr);
    const int lastAccum = 1 - mAccumIndex;
    auto beautyRgba = ctx.readTextureRGBA32F(mAccum[lastAccum].texture, mWidth, mHeight);
    auto albRgba = ctx.readTextureRGBA32F(mAovAlbedoAccum[lastAccum].texture, mWidth, mHeight);
    auto nrmRgba = ctx.readTextureRGBA32F(mAovNormalAccum[lastAccum].texture, mWidth, mHeight);

    const size_t nPix = static_cast<size_t>(mWidth) * mHeight;
    if (beautyRgba.size() != nPix * 4 || albRgba.size() != nPix * 4 || nrmRgba.size() != nPix * 4) {
        std::cerr << "[sexcrandr_wgpu] OIDN readback failed\n";
        return false;
    }
    std::vector<float> beautyRgb(nPix * 3), albRgb(nPix * 3), nrmRgb(nPix * 3);
    for (size_t i = 0; i < nPix; ++i) {
        beautyRgb[i * 3 + 0] = beautyRgba[i * 4 + 0];
        beautyRgb[i * 3 + 1] = beautyRgba[i * 4 + 1];
        beautyRgb[i * 3 + 2] = beautyRgba[i * 4 + 2];
        std::copy_n(&albRgba[i * 4], 3, &albRgb[i * 3]);
        std::copy_n(&nrmRgba[i * 4], 3, &nrmRgb[i * 3]);
    }
    auto tO0 = std::chrono::steady_clock::now();
    bool okOidn = WgpuContext::denoiseOidn(beautyRgb, &albRgb, &nrmRgb, mWidth, mHeight);
    auto tO1 = std::chrono::steady_clock::now();
    auto oMs = std::chrono::duration_cast<std::chrono::milliseconds>(tO1 - tO0).count();
    if (!okOidn) {
        std::cerr << "[sexcrandr_wgpu] OIDN requested but denoising failed or is unavailable\n";
        return false;
    }
    std::cout << "[sexcrandr_wgpu] OIDN v2.5.1 denoised " << mWidth << "x" << mHeight
              << " (" << oMs << " ms)\n";
    if (outElapsedMs) *outElapsedMs = static_cast<int>(oMs);
    for (size_t i = 0; i < nPix; ++i) {
        beautyRgba[i * 4 + 0] = std::max(0.0f, beautyRgb[i * 3 + 0]);
        beautyRgba[i * 4 + 1] = std::max(0.0f, beautyRgb[i * 3 + 1]);
        beautyRgba[i * 4 + 2] = std::max(0.0f, beautyRgb[i * 3 + 2]);
    }
    WGPUTexelCopyTextureInfo dst{};
    dst.texture = mAccum[lastAccum].texture;
    dst.aspect = WGPUTextureAspect_All;
    WGPUTexelCopyBufferLayout layout{};
    layout.bytesPerRow = mWidth * 16;
    layout.rowsPerImage = mHeight;
    WGPUExtent3D ext{mWidth, mHeight, 1};
    wgpuQueueWriteTexture(ctx.queue, &dst, beautyRgba.data(), beautyRgba.size() * sizeof(float), &layout, &ext);
    mDenoised = true;
    return true;
}

bool DeferredRenderer::renderStillToPng(const WgpuContext& ctx, const CameraState& cam, const RenderSettings& rs,
                                        uint32_t w, uint32_t h, int samples, const std::filesystem::path& outPng,
                                        std::vector<uint8_t>* memory) {
    resize(ctx, w, h);
    resetAccumulation();
    const int n = std::max(1, samples);
    const bool doOidn = rs.useOidn && (rs.pathtrace || rs.rtIndirect);
    RenderSettings capture = rs;
    if (n > 1) capture.realtime = false;
    if (rs.pathtrace || rs.rtIndirect) {
        ensureBvhForFlip(ctx, rs.flipBack);
        if (!mPtPipe || !mPtBG0 || !mPtBG1) {
            std::cerr << "[sexcrandr_wgpu] Ray tracing resources unavailable\n";
            return false;
        }
    }
    wgpuDevicePoll(ctx.device, true, nullptr);
    const auto begin = std::chrono::steady_clock::now();
    // Only a progress-aware headless caller opts into intermediate GPU fences.
    // Report completed samples, never the number merely submitted to the queue.
    const bool progress = std::getenv("SEXCRANDR_PROGRESS") != nullptr;
    const int batch = std::max(1, (n + 7) / 8);
    for (int i = 0; i < n; ++i) {
        renderSample(ctx, cam, capture, mHeadlessOut.view, !doOidn && (i == n - 1));
        if (progress && ((i + 1) % batch == 0 || i + 1 == n)) {
            wgpuDevicePoll(ctx.device, true, nullptr);
            std::cerr << "SEXCRANDR_STAGE:" << i + 1 << "/" << n << ":samples\n";
        }
    }
    wgpuDevicePoll(ctx.device, true, nullptr);

    const auto elapsed = std::chrono::steady_clock::now() - begin;
    std::cout << "[sexcrandr_wgpu] Render + GPU wait: "
              << std::chrono::duration<double, std::milli>(elapsed).count() << " ms\n";

    if (doOidn) {
        if (progress) std::cerr << "SEXCRANDR_STAGE:0/1:denoise\n";
        if (!denoiseAccumulated(ctx)) return false;
        const int lastAccum = 1 - mAccumIndex;

        // Run final GPU Optical Bloom + Blender 5 AgX Tonemap pass on denoised HDR!
        WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(ctx.device, nullptr);
        WGPURenderPassColorAttachment ca{};
        ca.view = mHeadlessOut.view;
        ca.depthSlice = WGPU_DEPTH_SLICE_UNDEFINED;
        ca.loadOp = WGPULoadOp_Clear;
        ca.storeOp = WGPUStoreOp_Store;
        WGPURenderPassDescriptor rpd{};
        rpd.colorAttachmentCount = 1; rpd.colorAttachments = &ca;
        WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
        wgpuRenderPassEncoderSetPipeline(pass, mTonemapRgba8Pipe);
        wgpuRenderPassEncoderSetBindGroup(pass, 0, mTonemapBG[lastAccum], 0, nullptr);
        wgpuRenderPassEncoderDraw(pass, 3, 1, 0, 0);
        wgpuRenderPassEncoderEnd(pass);
        wgpuRenderPassEncoderRelease(pass);
        WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, nullptr);
        wgpuQueueSubmit(ctx.queue, 1, &cb);
        wgpuCommandBufferRelease(cb);
        wgpuCommandEncoderRelease(enc);
        wgpuDevicePoll(ctx.device, true, nullptr);
    }

    if (progress) std::cerr << "SEXCRANDR_STAGE:0/1:encode\n";
    auto rgba = ctx.readTextureRGBA8(mHeadlessOut.texture, w, h);
    if (rgba.empty()) return false;
    if (outPng.has_parent_path()) std::filesystem::create_directories(outPng.parent_path());
#ifdef SEXCRANDR_HAS_PNG
    // libpng's fast lossless mode avoids making PNG compression the
    // dominant cost of single-frame captures.
    png_image image{};
    image.version = PNG_IMAGE_VERSION;
    image.width = w;
    image.height = h;
    image.format = PNG_FORMAT_RGBA;
    image.flags = PNG_IMAGE_FLAG_FAST;
    int ok;
    if (memory) {
        png_alloc_size_t size = PNG_IMAGE_PNG_SIZE_MAX(image);
        memory->resize(size);
        ok = png_image_write_to_memory(&image, memory->data(), &size, 0, rgba.data(), 0, nullptr);
        memory->resize(size);
    } else {
        ok = png_image_write_to_file(&image, outPng.string().c_str(), 0, rgba.data(), 0, nullptr);
    }
    png_image_free(&image);
#else
    if (memory) {
        memory->clear();
        return stbi_write_png_to_func([](void* ctx, void* bytes, int len) {
            auto& out = *static_cast<std::vector<uint8_t>*>(ctx);
            auto* first = static_cast<uint8_t*>(bytes);
            out.insert(out.end(), first, first + len);
        }, memory, w, h, 4, rgba.data(), w * 4) != 0;
    }
    int ok = stbi_write_png(outPng.string().c_str(), static_cast<int>(w), static_cast<int>(h), 4,
                            rgba.data(), static_cast<int>(w * 4));
#endif
    return ok != 0;
}

void DeferredRenderer::shutdown() {
    for (auto& mg : mMaterialsGpu) {
        if (mg.bindGroup) wgpuBindGroupRelease(mg.bindGroup);
        if (mg.uniformBuf) wgpuBufferRelease(mg.uniformBuf);
    }
    mMaterialsGpu.clear();
    for (auto& t : mEmbeddedTextures) t.release();
    mEmbeddedTextures.clear();

    mWhiteTex.release(); mBlackTex.release(); mFlatNormalTex.release();
    mTopBC.release(); mTopSurf.release(); mTopNorm.release(); mTopLay.release();
    mBotBC.release(); mBotSurf.release(); mBotNorm.release(); mBotLay.release();
    mMatLogoTex.release(); mFloorShadowTex.release(); mHdriTex.release(); mRtIndirect.release();
    mShadowDepth.release();
    for (int i = 0; i < 5; ++i) mGBufRT[i].release();
    mGBufDepth.release(); mHdrCurrent.release();
    mAovAlbedoCur.release(); mAovNormalCur.release();
    mAccum[0].release(); mAccum[1].release();
    mAovAlbedoAccum[0].release(); mAovAlbedoAccum[1].release();
    mAovNormalAccum[0].release(); mAovNormalAccum[1].release();
    mHeadlessOut.release();

    auto relBuf = [](WGPUBuffer& b) { if (b) { wgpuBufferRelease(b); b = nullptr; } };
    relBuf(mVertexBuf); relBuf(mIndexBuf); relBuf(mSlateVertexBuf); relBuf(mSlateIndexBuf);
    relBuf(mBvhNodeBuf); relBuf(mBvhTriBuf); relBuf(mBvhTriTail); relBuf(mBvhMatBuf);
    relBuf(mShadowUbo); relBuf(mFrameUbo); relBuf(mLightUbo); relBuf(mPtUbo); relBuf(mPostUbo); relBuf(mSlateMatUbo);

    auto relBG = [](WGPUBindGroup& g) { if (g) { wgpuBindGroupRelease(g); g = nullptr; } };
    relBG(mShadowBG); relBG(mFrameBG); relBG(mLightBG); relBG(mSlateMatBG);
    relBG(mPtBG0); relBG(mPtBG1);
    relBG(mAccumBG[0]); relBG(mAccumBG[1]);
    relBG(mAovAlbedoAccumBG[0]); relBG(mAovAlbedoAccumBG[1]);
    relBG(mAovNormalAccumBG[0]); relBG(mAovNormalAccumBG[1]);
    relBG(mTonemapBG[0]); relBG(mTonemapBG[1]);

    auto relBGL = [](WGPUBindGroupLayout& l) { if (l) { wgpuBindGroupLayoutRelease(l); l = nullptr; } };
    relBGL(mShadowBGL); relBGL(mFrameBGL); relBGL(mMatBGL); relBGL(mLightBGL); relBGL(mPostBGL);
    relBGL(mPtBGL0); relBGL(mPtBGL1);

    auto relPipe = [](WGPURenderPipeline& p) { if (p) { wgpuRenderPipelineRelease(p); p = nullptr; } };
    relPipe(mShadowPipe); relPipe(mGBufPipe); relPipe(mLightPipe);
    relPipe(mAccumPipe); relPipe(mTonemapDisplayPipe); relPipe(mTonemapRgba8Pipe);
    if (mPtPipe) { wgpuComputePipelineRelease(mPtPipe); mPtPipe = nullptr; }

    if (mLinearSampler) { wgpuSamplerRelease(mLinearSampler); mLinearSampler = nullptr; }
    if (mClampSampler)  { wgpuSamplerRelease(mClampSampler);  mClampSampler = nullptr; }
}

} // namespace sexcrandr::wgpu_app
