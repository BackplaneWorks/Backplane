#pragma once

#include "VecMath.h"
#include "SceneConfig.h"

#include <cstdint>
#include <filesystem>
#include <string>
#include <vector>

namespace sexcrandr::wgpu_app {

// Interleaved vertex shared by raster G-buffer pass & BVH builder (48 bytes)
struct GpuVertex {
    float pos[3];
    float normal[3];
    float tangent[4]; // xyz + bitangent sign w
    float uv[2];
};
static_assert(sizeof(GpuVertex) == 48);

enum class MeshRole : uint32_t {
    BoardTop = 0,
    BoardBot = 1,
    BoardEdge = 2,
    Component = 3,
    Solder = 4,
    Slate = 5,
};

struct EmbeddedImage {
    int width = 0;
    int height = 0;
    bool srgb = false;
    std::vector<uint8_t> rgba; // tightly packed RGBA8
};

struct LoadedMaterial {
    std::string name;
    MeshRole role = MeshRole::Component;
    float baseColor[4] = {0.8f, 0.8f, 0.8f, 1.0f};
    float metallic = 0.0f;
    float roughness = 0.45f;
    float clearcoat = 0.0f;
    float clearcoatRoughness = 0.10f;
    float anisotropy = 0.0f;
    float anisotropyDir[2] = {1.0f, 0.0f};
    float brushFilter = 0.0f; // >0 on brushed aluminum/steel lids
    float normalScale = 1.0f;
    bool doubleSided = true;
    bool transparent = false;

    int baseColorTex = -1; // index into LoadedScene::images (-1 = none)
    int mrTex = -1;        // glTF metallicRoughness (G=rough, B=metal)
    int normalTex = -1;    // tangent-space normal
};

struct LoadedSubmesh {
    std::string name;
    MeshRole role = MeshRole::Component;
    uint32_t firstVertex = 0;
    uint32_t vertexCount = 0;
    uint32_t firstIndex = 0;
    uint32_t indexCount = 0;
    int materialIndex = 0;
    Vec3 boundsMin{1e9f, 1e9f, 1e9f};
    Vec3 boundsMax{-1e9f, -1e9f, -1e9f};
};

struct LoadedScene {
    std::vector<GpuVertex> vertices;
    std::vector<uint32_t> indices;
    std::vector<LoadedMaterial> materials;
    std::vector<LoadedSubmesh> submeshes;
    std::vector<EmbeddedImage> images;

    // Assembly bounds in un-transformed GLB coordinates (meters)
    Vec3 assemblyMin{1e9f, 1e9f, 1e9f};
    Vec3 assemblyMax{-1e9f, -1e9f, -1e9f};
};

// Loads board.glb, components.glb, and solder.glb referenced by manifest.
LoadedScene loadSceneGeometry(const sexcrandr::SceneManifest& manifest);

} // namespace sexcrandr::wgpu_app
