#pragma once

#include "GltfLoader.h"
#include "VecMath.h"

#include <cstdint>
#include <vector>

namespace sexcrandr::wgpu_app {

// GPU-aligned BVH2 node (32 bytes = 2 x vec4)
struct alignas(16) GpuBvhNode {
    float bmin[3];
    uint32_t leftOrFirst; // if count > 0: firstTri; else: leftChild (rightChild = leftChild + 1)
    float bmax[3];
    uint32_t count;       // 0 = internal node, >0 = leaf triangle count
};
static_assert(sizeof(GpuBvhNode) == 32);

// GPU-aligned pre-transformed triangle for Möller-Trumbore + shading interpolation (112 bytes = 7 x vec4)
struct alignas(16) GpuBvhTri {
    float v0[3];  float u0;
    float e1[3];  float v0_uv;
    float e2[3];  float u1;
    float n0[3];  float v1_uv;
    float n1[3];  float u2;
    float n2[3];  float v2_uv;
    uint32_t matIdx;
    uint32_t role;
    float pad0;
    float pad1;
};
static_assert(sizeof(GpuBvhTri) == 112);

// Compact per-material record read by GPU path tracer / RT bounce pass (48 bytes = 3 x vec4)
struct alignas(16) GpuBvhMat {
    float baseColor[4]; // rgb + alpha
    float metallic;
    float roughness;
    float clearcoat;
    float clearcoatRoughness;
    float anisotropy;
    uint32_t role;
    float pad0;
    float pad1;
};
static_assert(sizeof(GpuBvhMat) == 48);

struct RayHit {
    bool hit = false;
    float t = 1e30f;
    uint32_t triIdx = 0;
    float u = 0.0f, v = 0.0f;
};

class SceneBvh {
  public:
    // Build binned-SAH BVH2 in world space (after applying `assembly` matrix to all scene vertices).
    void build(const LoadedScene& scene, const Mat4& assembly);

    // Fast CPU raycast (used for exact subject-aware 3D autofocus & component picking).
    RayHit intersect(const Vec3& origin, const Vec3& dir, float tMin = 1e-4f, float tMax = 1e30f) const;

    std::vector<GpuBvhNode> nodes;
    std::vector<GpuBvhTri> triangles;
    std::vector<GpuBvhMat> materials;
};

} // namespace sexcrandr::wgpu_app
