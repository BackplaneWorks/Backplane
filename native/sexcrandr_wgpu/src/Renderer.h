#pragma once

#include "Bvh.h"
#include "GltfLoader.h"
#include "VecMath.h"
#include "SceneConfig.h"
#include "WgpuContext.h"

#include <filesystem>
#include <future>
#include <array>
#include <memory>
#include <string>
#include <vector>

namespace sexcrandr::wgpu_app {

struct CameraState {
    float rollDeg = 0;
    float yawDeg = -22.0f;
    float pitchDeg = 32.0f;
    float distanceM = 0.24f;
    Vec3 targetOffset{0.0f, 0.004f, 0.0f};
    float focalLengthMm = 85.0f;
    float fstop = 18.0f;
    bool dofEnabled = true;
    bool autoFocus = true;
    float focusDistanceM = 0.24f;
    float focusOffsetMm = 0.0f;
    bool ortho = false;
};

struct RenderSettings {
    int bgMode = 0;            // 0=dark studio, 1=light studio, 2=KiCad gradient, 3=transparent
    int hdriIndex = 0;         // 0=procedural studio, >0 = bundled HDRI
    int toneMode = 0;          // 0=AgX Medium High, 1=ACES, 2=Linear
    bool flipBack = false;
    bool showBoard = true;
    bool showComponents = true;
    bool showSolder = true;
    bool showMat = true;
    bool showSilkscreen = true;
    bool showCopperOnly = false;
    bool chromePreview = false;
    bool realtime = false;
    bool pathtrace = false;    // Stage 2 progressive multi-bounce path tracer
    bool rtIndirect = false;   // Stage 2 interactive RT bounce/reflections
    bool useOidn = false;      // Stage 2 OIDN final export denoise

    float exposure = -0.35f;
    float keyIntensity = 1.0f;
    float envIntensity = 1.0f;
    float envRotationDeg = 0.0f;
    float maskOpacity = 1.0f;
    float bakedAO = 0.95f;
    float normalStrength = 1.0f;
    float clearCoatScale = 1.0f;
    float roughnessScale = 1.0f;
    float bloomAmount = 0.045f;
    float vignette = 0.075f;
    bool hasCustomTint = false;
    Vec3 maskTint{1.0f, 1.0f, 1.0f};
    Vec3 maskBare{0.55f, 0.55f, 0.55f};
    Vec3 clipMin{0.0f, 0.0f, 0.0f};
    Vec3 clipMax{0.0f, 0.0f, 0.0f};
};

class DeferredRenderer {
  public:
    ~DeferredRenderer() { shutdown(); }

    bool init(const WgpuContext& ctx, const std::filesystem::path& assetsDir,
              const std::filesystem::path& shadersDir, WGPUTextureFormat displayFormat);
    void prefetchScene(const sexcrandr::SceneManifest& manifest);
    bool loadScene(const WgpuContext& ctx, const sexcrandr::SceneManifest& manifest,
                   const std::filesystem::path& assetsDir);
    void resize(const WgpuContext& ctx, uint32_t w, uint32_t h);
    void resetAccumulation() { mSampleCount = 0; mDenoised = false; }
    uint32_t sampleCount() const { return mSampleCount; }
    bool isDenoised() const { return mDenoised; }

    // PCB-plane autofocus distance, before applying the manual focus offset.
    float computeAutofocusDistance(const CameraState& cam, const RenderSettings& rs, uint32_t w, uint32_t h) const;

    // Render one progressive sample (G-buffer + Shadow + Deferred Lighting + Accumulate)
    // and optionally tonemap into `targetView`.
    void renderSample(const WgpuContext& ctx, const CameraState& cam, const RenderSettings& rs,
                      WGPUTextureView targetView, bool runTonemap = true);

    // Re-tonemap the already-accumulated HDR buffer into `targetView` without tracing a new sample.
    void presentAccumulated(const WgpuContext& ctx, WGPUTextureView targetView);

    // Run OIDN v2.5.1 in-place on the settled accumulated HDR buffer using accumulated Albedo & Normal AOVs.
    bool denoiseAccumulated(const WgpuContext& ctx, int* outElapsedMs = nullptr);

    // Headless multi-sample capture -> PNG (with optional OIDN on Stage 2 path-traced HDR).
    bool renderStillToPng(const WgpuContext& ctx, const CameraState& cam, const RenderSettings& rs,
                          uint32_t w, uint32_t h, int samples, const std::filesystem::path& outPng,
                          std::vector<uint8_t>* memory = nullptr);

    // Offscreen target for a streamed session (`--serve`), sized by resize().
    WGPUTextureView offscreenView() const { return mHeadlessOut.view; }
    std::vector<uint8_t> readOffscreen(const WgpuContext& ctx) const {
        return ctx.readTextureRGBA8(mHeadlessOut.texture, mWidth, mHeight);
    }

    // Build/rebuild Stage 2 BVH when board flip changes.
    bool pollBvh(const WgpuContext& ctx, bool flipBack);
    void ensureBvhForFlip(const WgpuContext& ctx, bool flipBack);

    // Accessors for UI / picking
    const SceneBvh& bvh() const { return mBvh; }
    Mat4 assemblyMatrix(bool flipBack) const;
    float topPlaneY(bool flipBack) const;
    // Cut the assembly to a board-local box, given as 0..1 along width, height
    // and depth (glTF X, Y, Z). Axes that are not `cut` stay whole.
    void setCutaway(RenderSettings& rs, const std::array<bool, 3>& cut, Vec3 lo, Vec3 hi) const;
    void loadHdriIfNeeded(const WgpuContext& ctx, const std::filesystem::path& hdrPath);

    void shutdown();

  private:
    struct MaterialGpu {
        WGPUBuffer uniformBuf = nullptr;
        WGPUBindGroup bindGroup = nullptr;
        MeshRole role = MeshRole::Component;
        bool transparent = false;
    };

    void createPipelines(const WgpuContext& ctx, const std::filesystem::path& shadersDir,
                         WGPUTextureFormat displayFormat);
    void createTargets(const WgpuContext& ctx, uint32_t w, uint32_t h);
    void buildFloorShadowMap(const WgpuContext& ctx, bool flipBack);
    void rebuildLightingBindGroup(const WgpuContext& ctx);
    void rebuildAccumBindGroups(const WgpuContext& ctx);
    void rebuildPathTraceBindGroups(const WgpuContext& ctx);
    void createBvhGpuBuffers(const WgpuContext& ctx);

    sexcrandr::SceneManifest mManifest;
    struct BoardImage {
        int w = 0, h = 0;
        std::shared_ptr<unsigned char> data;
    };
    std::array<std::future<BoardImage>, 8> mImages;
    std::future<LoadedScene> mGeometry;
    LoadedScene mScene;
    SceneBvh mBvh;
    std::future<SceneBvh> mPending;
    int mPendingFlip = -1;
    int mBvhFlipState = -1;

    uint32_t mWidth = 0;
    uint32_t mHeight = 0;
    uint32_t mSampleCount = 0;
    int mAccumIndex = 0; // ping-pong between mAccum[0] and mAccum[1]
    bool mDenoised = false;
    WGPUTextureFormat mDisplayFormat = WGPUTextureFormat_RGBA8Unorm;

    // Geometry buffers
    WGPUBuffer mVertexBuf = nullptr;
    WGPUBuffer mIndexBuf = nullptr;
    WGPUBuffer mSlateVertexBuf = nullptr;
    WGPUBuffer mSlateIndexBuf = nullptr;

    // Stage 2 GPU BVH buffers (uploaded on demand per assembly orientation)
    WGPUBuffer mBvhNodeBuf = nullptr;
    WGPUBuffer mBvhTriBuf = nullptr;
    WGPUBuffer mBvhTriTail = nullptr;
    WGPUBuffer mBvhMatBuf = nullptr;

    // Samplers
    WGPUSampler mLinearSampler = nullptr;
    WGPUSampler mClampSampler = nullptr;

    // Textures
    GpuTexture mWhiteTex, mBlackTex, mFlatNormalTex;
    GpuTexture mTopBC, mTopSurf, mTopNorm, mTopLay;
    GpuTexture mBotBC, mBotSurf, mBotNorm, mBotLay;
    GpuTexture mMatLogoTex;
    GpuTexture mFloorShadowTex;
    GpuTexture mHdriTex;
    std::string mLoadedHdriPath;
    std::vector<GpuTexture> mEmbeddedTextures;

    // Render targets
    static constexpr uint32_t kShadowSize = 2048;
    GpuTexture mShadowDepth;
    GpuTexture mGBufRT[5]; // RT0..RT4 (RGBA16Float)
    GpuTexture mGBufDepth; // Depth32Float
    GpuTexture mHdrCurrent;        // RGBA32Float (single sample lighting / path-trace output)
    GpuTexture mAccum[2];          // RGBA32Float (running HDR average ping-pong)
    GpuTexture mAovAlbedoCur;      // RGBA32Float (Stage 2 OIDN albedo AOV current sample)
    GpuTexture mAovNormalCur;      // RGBA32Float (Stage 2 OIDN normal AOV current sample)
    GpuTexture mAovAlbedoAccum[2]; // RGBA32Float (Stage 2 OIDN albedo AOV running average)
    GpuTexture mAovNormalAccum[2]; // RGBA32Float (Stage 2 OIDN normal AOV running average)
    GpuTexture mRtIndirect;        // RGBA16Float (placeholder)
    GpuTexture mHeadlessOut;       // RGBA8Unorm (for headless PNG readback)

    // Uniform buffers
    WGPUBuffer mShadowUbo = nullptr;
    WGPUBuffer mFrameUbo = nullptr;
    WGPUBuffer mLightUbo = nullptr;
    WGPUBuffer mPtUbo = nullptr;
    WGPUBuffer mPostUbo = nullptr;
    WGPUBuffer mSlateMatUbo = nullptr;

    // Bind group layouts & bind groups
    WGPUBindGroupLayout mShadowBGL = nullptr;
    WGPUBindGroupLayout mFrameBGL = nullptr;
    WGPUBindGroupLayout mMatBGL = nullptr;
    WGPUBindGroupLayout mLightBGL = nullptr;
    WGPUBindGroupLayout mPostBGL = nullptr;
    WGPUBindGroupLayout mPtBGL0 = nullptr;
    WGPUBindGroupLayout mPtBGL1 = nullptr;

    WGPUBindGroup mShadowBG = nullptr;
    WGPUBindGroup mFrameBG = nullptr;
    WGPUBindGroup mLightBG = nullptr;
    WGPUBindGroup mPtBG0 = nullptr;
    WGPUBindGroup mPtBG1 = nullptr;
    WGPUBindGroup mAccumBG[2] = {nullptr, nullptr};
    WGPUBindGroup mAovAlbedoAccumBG[2] = {nullptr, nullptr};
    WGPUBindGroup mAovNormalAccumBG[2] = {nullptr, nullptr};
    WGPUBindGroup mTonemapBG[2] = {nullptr, nullptr};
    WGPUBindGroup mSlateMatBG = nullptr;

    std::vector<MaterialGpu> mMaterialsGpu;

    // Pipelines
    WGPURenderPipeline mShadowPipe = nullptr;
    WGPURenderPipeline mGBufPipe = nullptr;
    WGPURenderPipeline mLightPipe = nullptr;
    std::filesystem::path mShaderDir;
    void createTracePipeline(const WgpuContext& ctx);
    WGPUComputePipeline mPtPipe = nullptr;
    WGPURenderPipeline mAccumPipe = nullptr;
    WGPURenderPipeline mTonemapDisplayPipe = nullptr;
    WGPURenderPipeline mTonemapRgba8Pipe = nullptr;
};

} // namespace sexcrandr::wgpu_app
