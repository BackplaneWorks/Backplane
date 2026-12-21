#include "Bvh.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <numeric>

namespace sexcrandr::wgpu_app {

namespace {

struct Aabb {
    Vec3 mn{1e30f, 1e30f, 1e30f};
    Vec3 mx{-1e30f, -1e30f, -1e30f};
    void grow(const Vec3& p) { mn = vmin(mn, p); mx = vmax(mx, p); }
    void grow(const Aabb& b) { mn = vmin(mn, b.mn); mx = vmax(mx, b.mx); }
    float area() const {
        Vec3 e = mx - mn;
        if (e.x < 0 || e.y < 0 || e.z < 0) return 0.0f;
        return 2.0f * (e.x * e.y + e.y * e.z + e.z * e.x);
    }
};

struct TriBuild {
    Aabb box;
    Vec3 centroid;
    uint32_t srcIdx;
};

inline bool intersectAabb(const Vec3& orig, const Vec3& invDir, const float bmin[3], const float bmax[3],
                          float tMin, float tMax, float& tHit) {
    float tx1 = (bmin[0] - orig.x) * invDir.x;
    float tx2 = (bmax[0] - orig.x) * invDir.x;
    float t0 = std::min(tx1, tx2), t1 = std::max(tx1, tx2);
    float ty1 = (bmin[1] - orig.y) * invDir.y;
    float ty2 = (bmax[1] - orig.y) * invDir.y;
    t0 = std::max(t0, std::min(ty1, ty2));
    t1 = std::min(t1, std::max(ty1, ty2));
    float tz1 = (bmin[2] - orig.z) * invDir.z;
    float tz2 = (bmax[2] - orig.z) * invDir.z;
    t0 = std::max(t0, std::min(tz1, tz2));
    t1 = std::min(t1, std::max(tz1, tz2));
    tHit = t0;
    return t1 >= std::max(t0, tMin) && t0 < tMax;
}

} // namespace

void SceneBvh::build(const LoadedScene& scene, const Mat4& assembly) {
    nodes.clear();
    triangles.clear();
    materials.clear();

    materials.resize(scene.materials.size());
    for (size_t i = 0; i < scene.materials.size(); ++i) {
        const auto& src = scene.materials[i];
        auto& dst = materials[i];
        for (int k = 0; k < 4; ++k) dst.baseColor[k] = src.baseColor[k];
        dst.metallic = src.metallic;
        dst.roughness = src.roughness;
        dst.clearcoat = src.clearcoat;
        dst.clearcoatRoughness = src.clearcoatRoughness;
        dst.anisotropy = src.anisotropy;
        dst.role = static_cast<uint32_t>(src.role);
        dst.pad0 = 0.0f; dst.pad1 = 0.0f;
    }

    std::vector<GpuBvhTri> rawTris;
    std::vector<TriBuild> buildInfo;
    rawTris.reserve(scene.indices.size() / 3);
    buildInfo.reserve(scene.indices.size() / 3);

    for (const auto& sm : scene.submeshes) {
        for (uint32_t i = 0; i + 2 < sm.indexCount; i += 3) {
            const auto& v0 = scene.vertices[scene.indices[sm.firstIndex + i]];
            const auto& v1 = scene.vertices[scene.indices[sm.firstIndex + i + 1]];
            const auto& v2 = scene.vertices[scene.indices[sm.firstIndex + i + 2]];
            Vec3 p0 = assembly.transformPoint({v0.pos[0], v0.pos[1], v0.pos[2]});
            Vec3 p1 = assembly.transformPoint({v1.pos[0], v1.pos[1], v1.pos[2]});
            Vec3 p2 = assembly.transformPoint({v2.pos[0], v2.pos[1], v2.pos[2]});
            Vec3 e1 = p1 - p0;
            Vec3 e2 = p2 - p0;
            if (length(cross(e1, e2)) < 1e-13f) continue;

            Vec3 n0 = normalize(assembly.transformDir({v0.normal[0], v0.normal[1], v0.normal[2]}));
            Vec3 n1 = normalize(assembly.transformDir({v1.normal[0], v1.normal[1], v1.normal[2]}));
            Vec3 n2 = normalize(assembly.transformDir({v2.normal[0], v2.normal[1], v2.normal[2]}));

            GpuBvhTri t{};
            t.v0[0] = p0.x; t.v0[1] = p0.y; t.v0[2] = p0.z; t.u0 = v0.uv[0];
            t.e1[0] = e1.x; t.e1[1] = e1.y; t.e1[2] = e1.z; t.v0_uv = v0.uv[1];
            t.e2[0] = e2.x; t.e2[1] = e2.y; t.e2[2] = e2.z; t.u1 = v1.uv[0];
            t.n0[0] = n0.x; t.n0[1] = n0.y; t.n0[2] = n0.z; t.v1_uv = v1.uv[1];
            t.n1[0] = n1.x; t.n1[1] = n1.y; t.n1[2] = n1.z; t.u2 = v2.uv[0];
            t.n2[0] = n2.x; t.n2[1] = n2.y; t.n2[2] = n2.z; t.v2_uv = v2.uv[1];
            t.matIdx = static_cast<uint32_t>(sm.materialIndex);
            t.role = static_cast<uint32_t>(sm.role);

            TriBuild tb;
            tb.box.grow(p0); tb.box.grow(p1); tb.box.grow(p2);
            tb.centroid = (p0 + p1 + p2) * (1.0f / 3.0f);
            tb.srcIdx = static_cast<uint32_t>(rawTris.size());

            rawTris.push_back(t);
            buildInfo.push_back(tb);
        }
    }

    if (rawTris.empty()) {
        GpuBvhNode dummy{};
        nodes.push_back(dummy);
        return;
    }

    nodes.reserve(rawTris.size() * 2);
    nodes.emplace_back(); // root = 0

    struct Bin { Aabb box; uint32_t count = 0; };

    auto subdivide = [&](auto&& self, uint32_t nodeIdx, uint32_t first, uint32_t count, int depth) -> void {
        constexpr int kBins = 16;
        Aabb bounds, centBounds;
        for (uint32_t i = first; i < first + count; ++i) {
            bounds.grow(buildInfo[i].box);
            centBounds.grow(buildInfo[i].centroid);
        }
        auto& node = nodes[nodeIdx];
        node.bmin[0] = bounds.mn.x; node.bmin[1] = bounds.mn.y; node.bmin[2] = bounds.mn.z;
        node.bmax[0] = bounds.mx.x; node.bmax[1] = bounds.mx.y; node.bmax[2] = bounds.mx.z;

        // GPU traversal stores at most one pending sibling per level.
        // Stop splitting pathological trees instead of silently dropping hits.
        if (count <= 4 || depth == 32) {
            node.leftOrFirst = first;
            node.count = count;
            return;
        }

        float bestCost = 1e30f;
        int bestAxis = -1;
        float bestSplit = 0.0f;

        for (int axis = 0; axis < 3; ++axis) {
            float cMin = centBounds.mn[axis];
            float cMax = centBounds.mx[axis];
            float span = cMax - cMin;
            if (span < 1e-7f) continue;

            Bin bins[kBins];
            float scale = static_cast<float>(kBins) / span;
            for (uint32_t i = first; i < first + count; ++i) {
                int b = std::min(kBins - 1, std::max(0, static_cast<int>((buildInfo[i].centroid[axis] - cMin) * scale)));
                bins[b].count++;
                bins[b].box.grow(buildInfo[i].box);
            }

            float leftArea[kBins - 1], rightArea[kBins - 1];
            uint32_t leftCount[kBins - 1], rightCount[kBins - 1];
            Aabb lb, rb;
            uint32_t lc = 0, rc = 0;
            for (int i = 0; i < kBins - 1; ++i) {
                lc += bins[i].count;
                lb.grow(bins[i].box);
                leftCount[i] = lc;
                leftArea[i] = lb.area();

                int ri = kBins - 1 - i;
                rc += bins[ri].count;
                rb.grow(bins[ri].box);
                rightCount[kBins - 2 - i] = rc;
                rightArea[kBins - 2 - i] = rb.area();
            }

            for (int i = 0; i < kBins - 1; ++i) {
                if (leftCount[i] == 0 || rightCount[i] == 0) continue;
                float cost = leftCount[i] * leftArea[i] + rightCount[i] * rightArea[i];
                if (cost < bestCost) {
                    bestCost = cost;
                    bestAxis = axis;
                    bestSplit = cMin + span * (static_cast<float>(i + 1) / kBins);
                }
            }
        }

        float leafCost = static_cast<float>(count) * bounds.area();
        if (bestAxis < 0 || bestCost >= leafCost) {
            node.leftOrFirst = first;
            node.count = count;
            return;
        }

        auto midIt = std::partition(buildInfo.begin() + first, buildInfo.begin() + first + count,
                                    [&](const TriBuild& tb) { return tb.centroid[bestAxis] < bestSplit; });
        uint32_t leftCnt = static_cast<uint32_t>(midIt - (buildInfo.begin() + first));
        if (leftCnt == 0 || leftCnt == count) {
            leftCnt = count / 2;
        }

        uint32_t leftChild = static_cast<uint32_t>(nodes.size());
        nodes.emplace_back();
        nodes.emplace_back();
        nodes[nodeIdx].leftOrFirst = leftChild;
        nodes[nodeIdx].count = 0;

        self(self, leftChild, first, leftCnt, depth + 1);
        self(self, leftChild + 1, first + leftCnt, count - leftCnt, depth + 1);
    };

    subdivide(subdivide, 0, 0, static_cast<uint32_t>(buildInfo.size()), 0);

    triangles.resize(buildInfo.size());
    for (size_t i = 0; i < buildInfo.size(); ++i) {
        triangles[i] = rawTris[buildInfo[i].srcIdx];
    }
}

RayHit SceneBvh::intersect(const Vec3& origin, const Vec3& dir, float tMin, float tMax) const {
    RayHit best;
    best.t = tMax;
    if (nodes.empty() || triangles.empty()) return best;

    Vec3 invDir{
        std::abs(dir.x) > 1e-12f ? 1.0f / dir.x : 1e12f,
        std::abs(dir.y) > 1e-12f ? 1.0f / dir.y : 1e12f,
        std::abs(dir.z) > 1e-12f ? 1.0f / dir.z : 1e12f,
    };

    uint32_t stack[64];
    int sp = 0;
    float rootT = 0.0f;
    if (!intersectAabb(origin, invDir, nodes[0].bmin, nodes[0].bmax, tMin, best.t, rootT)) {
        return best;
    }
    stack[sp++] = 0;

    while (sp > 0) {
        const auto& n = nodes[stack[--sp]];
        if (n.count > 0) {
            for (uint32_t i = 0; i < n.count; ++i) {
                const auto& tri = triangles[n.leftOrFirst + i];
                Vec3 e1{tri.e1[0], tri.e1[1], tri.e1[2]};
                Vec3 e2{tri.e2[0], tri.e2[1], tri.e2[2]};
                Vec3 h = cross(dir, e2);
                float a = dot(e1, h);
                if (std::abs(a) < 1e-12f) continue;
                float f = 1.0f / a;
                Vec3 s = origin - Vec3{tri.v0[0], tri.v0[1], tri.v0[2]};
                float u = f * dot(s, h);
                if (u < 0.0f || u > 1.0f) continue;
                Vec3 q = cross(s, e1);
                float v = f * dot(dir, q);
                if (v < 0.0f || u + v > 1.0f) continue;
                float t = f * dot(e2, q);
                if (t > tMin && t < best.t) {
                    best.hit = true;
                    best.t = t;
                    best.triIdx = n.leftOrFirst + i;
                    best.u = u;
                    best.v = v;
                }
            }
        } else {
            uint32_t c0 = n.leftOrFirst;
            uint32_t c1 = c0 + 1;
            float t0 = 1e30f, t1 = 1e30f;
            bool h0 = intersectAabb(origin, invDir, nodes[c0].bmin, nodes[c0].bmax, tMin, best.t, t0);
            bool h1 = intersectAabb(origin, invDir, nodes[c1].bmin, nodes[c1].bmax, tMin, best.t, t1);
            if (h0 && h1) {
                if (t0 < t1) {
                    if (sp < 63) stack[sp++] = c1;
                    if (sp < 63) stack[sp++] = c0;
                } else {
                    if (sp < 63) stack[sp++] = c0;
                    if (sp < 63) stack[sp++] = c1;
                }
            } else if (h0 && sp < 64) {
                stack[sp++] = c0;
            } else if (h1 && sp < 64) {
                stack[sp++] = c1;
            }
        }
    }
    return best;
}

} // namespace sexcrandr::wgpu_app
