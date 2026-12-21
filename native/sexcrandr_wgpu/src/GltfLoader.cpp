#define CGLTF_IMPLEMENTATION
#include <cgltf.h>

#include "GltfLoader.h"

#include <stb_image.h>

#include <algorithm>
#include <cmath>
#include <cstring>
#include <iostream>
#include <stdexcept>
#include <unordered_map>

namespace sexcrandr::wgpu_app {

namespace {

Mat4 nodeLocalMatrix(const cgltf_node* node) {
    if (node->has_matrix) {
        Mat4 r;
        std::memcpy(r.m, node->matrix, sizeof(float) * 16);
        return r;
    }
    Mat4 t = node->has_translation
        ? Mat4::translation({node->translation[0], node->translation[1], node->translation[2]})
        : Mat4::identity();
    Mat4 rot = node->has_rotation
        ? Mat4::fromQuat(node->rotation[0], node->rotation[1], node->rotation[2], node->rotation[3])
        : Mat4::identity();
    Mat4 sc = node->has_scale
        ? Mat4::scale({node->scale[0], node->scale[1], node->scale[2]})
        : Mat4::identity();
    return t * rot * sc;
}

Mat4 nodeWorldMatrix(const cgltf_node* node) {
    Mat4 m = nodeLocalMatrix(node);
    const cgltf_node* p = node->parent;
    while (p) {
        m = nodeLocalMatrix(p) * m;
        p = p->parent;
    }
    return m;
}

int decodeGltfImage(const cgltf_image* img, bool srgb, const std::filesystem::path& baseDir,
                    std::vector<EmbeddedImage>& outImages,
                    std::unordered_map<const cgltf_image*, int>& cache) {
    if (!img) return -1;
    auto it = cache.find(img);
    if (it != cache.end()) return it->second;

    int w = 0, h = 0, ch = 0;
    stbi_uc* pixels = nullptr;
    if (img->buffer_view && img->buffer_view->buffer && img->buffer_view->buffer->data) {
        const auto* bytes = static_cast<const stbi_uc*>(img->buffer_view->buffer->data) + img->buffer_view->offset;
        pixels = stbi_load_from_memory(bytes, static_cast<int>(img->buffer_view->size), &w, &h, &ch, 4);
    } else if (img->uri && img->uri[0] != '\0') {
        auto full = baseDir / img->uri;
        pixels = stbi_load(full.string().c_str(), &w, &h, &ch, 4);
    }
    if (!pixels || w <= 0 || h <= 0) {
        if (pixels) stbi_image_free(pixels);
        return -1;
    }
    EmbeddedImage ei;
    ei.width = w;
    ei.height = h;
    ei.srgb = srgb;
    ei.rgba.assign(pixels, pixels + static_cast<size_t>(w) * h * 4);
    stbi_image_free(pixels);

    int idx = static_cast<int>(outImages.size());
    outImages.push_back(std::move(ei));
    cache[img] = idx;
    return idx;
}

// Compute analytical per-vertex tangents from UV gradients (falls back to orthonormal basis).
void computeTangents(std::vector<GpuVertex>& verts, uint32_t firstVert, uint32_t vertCount,
                     const std::vector<uint32_t>& indices, uint32_t firstIdx, uint32_t idxCount,
                     bool hasExplicitTangents) {
    if (hasExplicitTangents) return;
    std::vector<Vec3> tan1(vertCount, Vec3{0, 0, 0});
    std::vector<Vec3> tan2(vertCount, Vec3{0, 0, 0});
    for (uint32_t i = 0; i + 2 < idxCount; i += 3) {
        uint32_t i0 = indices[firstIdx + i] - firstVert;
        uint32_t i1 = indices[firstIdx + i + 1] - firstVert;
        uint32_t i2 = indices[firstIdx + i + 2] - firstVert;
        if (i0 >= vertCount || i1 >= vertCount || i2 >= vertCount) continue;
        const auto& v0 = verts[firstVert + i0];
        const auto& v1 = verts[firstVert + i1];
        const auto& v2 = verts[firstVert + i2];
        Vec3 e1{v1.pos[0] - v0.pos[0], v1.pos[1] - v0.pos[1], v1.pos[2] - v0.pos[2]};
        Vec3 e2{v2.pos[0] - v0.pos[0], v2.pos[1] - v0.pos[1], v2.pos[2] - v0.pos[2]};
        float du1 = v1.uv[0] - v0.uv[0], dv1 = v1.uv[1] - v0.uv[1];
        float du2 = v2.uv[0] - v0.uv[0], dv2 = v2.uv[1] - v0.uv[1];
        float det = du1 * dv2 - du2 * dv1;
        if (std::abs(det) < 1e-12f) continue;
        float r = 1.0f / det;
        Vec3 sdir = (e1 * dv2 - e2 * dv1) * r;
        Vec3 tdir = (e2 * du1 - e1 * du2) * r;
        tan1[i0] += sdir; tan1[i1] += sdir; tan1[i2] += sdir;
        tan2[i0] += tdir; tan2[i1] += tdir; tan2[i2] += tdir;
    }
    for (uint32_t i = 0; i < vertCount; ++i) {
        auto& v = verts[firstVert + i];
        Vec3 n = normalize({v.normal[0], v.normal[1], v.normal[2]});
        v.normal[0] = n.x; v.normal[1] = n.y; v.normal[2] = n.z;
        Vec3 t = tan1[i] - n * dot(n, tan1[i]);
        if (dot(t, t) > 1e-10f) {
            t = normalize(t);
            float w = (dot(cross(n, t), tan2[i]) < 0.0f) ? -1.0f : 1.0f;
            v.tangent[0] = t.x; v.tangent[1] = t.y; v.tangent[2] = t.z; v.tangent[3] = w;
        } else {
            Vec3 ref = std::abs(n.x) < 0.9f ? Vec3{1, 0, 0} : Vec3{0, 0, 1};
            Vec3 fallbackT = normalize(cross(n, ref));
            v.tangent[0] = fallbackT.x; v.tangent[1] = fallbackT.y; v.tangent[2] = fallbackT.z; v.tangent[3] = 1.0f;
        }
    }
}

void appendGlbFile(const std::filesystem::path& path, MeshRole defaultRole, LoadedScene& scene) {
    if (!std::filesystem::is_regular_file(path)) return;
    cgltf_options options{};
    cgltf_data* data = nullptr;
    if (cgltf_parse_file(&options, path.string().c_str(), &data) != cgltf_result_success) {
        throw std::runtime_error("cgltf_parse_file failed: " + path.string());
    }
    if (cgltf_load_buffers(&options, data, path.string().c_str()) != cgltf_result_success) {
        cgltf_free(data);
        throw std::runtime_error("cgltf_load_buffers failed: " + path.string());
    }

    std::unordered_map<const cgltf_image*, int> imgCache;
    std::unordered_map<const cgltf_material*, int> matMap;
    const auto baseDir = path.parent_path();

    auto getMatIndex = [&](const cgltf_material* m, MeshRole role) -> int {
        if (!m) {
            LoadedMaterial lm;
            lm.role = role;
            lm.name = "default";
            int idx = static_cast<int>(scene.materials.size());
            scene.materials.push_back(std::move(lm));
            return idx;
        }
        auto it = matMap.find(m);
        if (it != matMap.end()) return it->second;

        LoadedMaterial lm;
        lm.role = role;
        lm.name = m->name ? m->name : "";
        lm.doubleSided = m->double_sided != 0 || role == MeshRole::Component || role == MeshRole::BoardEdge;
        lm.transparent = (m->alpha_mode == cgltf_alpha_mode_blend);
        if (m->has_pbr_metallic_roughness) {
            const auto& pbr = m->pbr_metallic_roughness;
            for (int k = 0; k < 4; ++k) lm.baseColor[k] = pbr.base_color_factor[k];
            lm.metallic = pbr.metallic_factor;
            lm.roughness = pbr.roughness_factor;
            if (pbr.base_color_texture.texture && pbr.base_color_texture.texture->image) {
                lm.baseColorTex = decodeGltfImage(pbr.base_color_texture.texture->image, true, baseDir, scene.images, imgCache);
            }
            if (pbr.metallic_roughness_texture.texture && pbr.metallic_roughness_texture.texture->image) {
                lm.mrTex = decodeGltfImage(pbr.metallic_roughness_texture.texture->image, false, baseDir, scene.images, imgCache);
            }
        }
        if (m->normal_texture.texture && m->normal_texture.texture->image) {
            lm.normalTex = decodeGltfImage(m->normal_texture.texture->image, false, baseDir, scene.images, imgCache);
            lm.normalScale = m->normal_texture.scale > 0.0f ? m->normal_texture.scale : 1.0f;
        }
        if (m->has_clearcoat) {
            lm.clearcoat = m->clearcoat.clearcoat_factor;
            lm.clearcoatRoughness = m->clearcoat.clearcoat_roughness_factor;
        }
        if (m->has_anisotropy) {
            lm.anisotropy = m->anisotropy.anisotropy_strength;
            float ang = m->anisotropy.anisotropy_rotation;
            lm.anisotropyDir[0] = std::cos(ang);
            lm.anisotropyDir[1] = std::sin(ang);
        }
        // Match Filament V8 brushed metal detection (aluminium_top / brushed steel lids)
        if (lm.name.find("aluminium_top") != std::string::npos || lm.name.find("brushed") != std::string::npos) {
            lm.brushFilter = 0.65f;
            lm.anisotropy = std::max(lm.anisotropy, 0.55f);
        } else if (lm.metallic > 0.6f && lm.mrTex >= 0) {
            lm.brushFilter = 0.35f;
        }
        int idx = static_cast<int>(scene.materials.size());
        scene.materials.push_back(std::move(lm));
        matMap[m] = idx;
        return idx;
    };

    for (cgltf_size ni = 0; ni < data->nodes_count; ++ni) {
        const cgltf_node* node = &data->nodes[ni];
        if (!node->mesh) continue;
        const std::string nodeName = node->name ? node->name : (node->mesh->name ? node->mesh->name : "");
        MeshRole role = defaultRole;
        if (defaultRole == MeshRole::BoardTop) {
            if (nodeName == "board_bot" || nodeName.find("bot") != std::string::npos) role = MeshRole::BoardBot;
            else if (nodeName == "board_edge" || nodeName.find("edge") != std::string::npos) role = MeshRole::BoardEdge;
            else role = MeshRole::BoardTop;
        }
        Mat4 world = nodeWorldMatrix(node);
        bool mirrored = world.det3x3() < 0.0f;

        for (cgltf_size pi = 0; pi < node->mesh->primitives_count; ++pi) {
            const cgltf_primitive& prim = node->mesh->primitives[pi];
            if (prim.type != cgltf_primitive_type_triangles) continue;

            const cgltf_accessor* accPos = nullptr;
            const cgltf_accessor* accNorm = nullptr;
            const cgltf_accessor* accTan = nullptr;
            const cgltf_accessor* accUv = nullptr;
            for (cgltf_size ai = 0; ai < prim.attributes_count; ++ai) {
                const auto& attr = prim.attributes[ai];
                if (attr.type == cgltf_attribute_type_position) accPos = attr.data;
                else if (attr.type == cgltf_attribute_type_normal) accNorm = attr.data;
                else if (attr.type == cgltf_attribute_type_tangent) accTan = attr.data;
                else if (attr.type == cgltf_attribute_type_texcoord && attr.index == 0) accUv = attr.data;
            }
            if (!accPos || accPos->count == 0) continue;

            const uint32_t firstVert = static_cast<uint32_t>(scene.vertices.size());
            const uint32_t vertCount = static_cast<uint32_t>(accPos->count);
            scene.vertices.resize(firstVert + vertCount);

            LoadedSubmesh sm;
            sm.name = nodeName;
            sm.role = role;
            sm.firstVertex = firstVert;
            sm.vertexCount = vertCount;
            sm.materialIndex = getMatIndex(prim.material, role);

            for (uint32_t vi = 0; vi < vertCount; ++vi) {
                float p[3] = {0, 0, 0};
                float n[3] = {0, 1, 0};
                float t[4] = {1, 0, 0, 1};
                float uv[2] = {0, 0};
                cgltf_accessor_read_float(accPos, vi, p, 3);
                if (accNorm) cgltf_accessor_read_float(accNorm, vi, n, 3);
                if (accTan) cgltf_accessor_read_float(accTan, vi, t, 4);
                if (accUv) cgltf_accessor_read_float(accUv, vi, uv, 2);

                Vec3 wp = world.transformPoint({p[0], p[1], p[2]});
                Vec3 wn = normalize(world.transformDir({n[0], n[1], n[2]}));
                Vec3 wt = normalize(world.transformDir({t[0], t[1], t[2]}));

                auto& dst = scene.vertices[firstVert + vi];
                dst.pos[0] = wp.x; dst.pos[1] = wp.y; dst.pos[2] = wp.z;
                dst.normal[0] = wn.x; dst.normal[1] = wn.y; dst.normal[2] = wn.z;
                dst.tangent[0] = wt.x; dst.tangent[1] = wt.y; dst.tangent[2] = wt.z;
                dst.tangent[3] = mirrored ? -t[3] : t[3];
                dst.uv[0] = uv[0]; dst.uv[1] = uv[1];

                sm.boundsMin = vmin(sm.boundsMin, wp);
                sm.boundsMax = vmax(sm.boundsMax, wp);
                scene.assemblyMin = vmin(scene.assemblyMin, wp);
                scene.assemblyMax = vmax(scene.assemblyMax, wp);
            }

            const uint32_t firstIdx = static_cast<uint32_t>(scene.indices.size());
            if (prim.indices && prim.indices->count >= 3) {
                const uint32_t ic = static_cast<uint32_t>(prim.indices->count);
                scene.indices.reserve(firstIdx + ic);
                for (uint32_t i = 0; i + 2 < ic; i += 3) {
                    uint32_t i0 = static_cast<uint32_t>(cgltf_accessor_read_index(prim.indices, i));
                    uint32_t i1 = static_cast<uint32_t>(cgltf_accessor_read_index(prim.indices, i + 1));
                    uint32_t i2 = static_cast<uint32_t>(cgltf_accessor_read_index(prim.indices, i + 2));
                    if (mirrored) std::swap(i1, i2);
                    scene.indices.push_back(firstVert + i0);
                    scene.indices.push_back(firstVert + i1);
                    scene.indices.push_back(firstVert + i2);
                }
            } else {
                for (uint32_t i = 0; i + 2 < vertCount; i += 3) {
                    uint32_t i0 = i, i1 = i + 1, i2 = i + 2;
                    if (mirrored) std::swap(i1, i2);
                    scene.indices.push_back(firstVert + i0);
                    scene.indices.push_back(firstVert + i1);
                    scene.indices.push_back(firstVert + i2);
                }
            }
            sm.firstIndex = firstIdx;
            sm.indexCount = static_cast<uint32_t>(scene.indices.size()) - firstIdx;

            // Compute flat normals if missing from GLB
            if (!accNorm) {
                for (uint32_t vi = 0; vi < vertCount; ++vi) {
                    auto& v = scene.vertices[firstVert + vi];
                    v.normal[0] = v.normal[1] = v.normal[2] = 0.0f;
                }
                for (uint32_t i = 0; i + 2 < sm.indexCount; i += 3) {
                    auto& v0 = scene.vertices[scene.indices[firstIdx + i]];
                    auto& v1 = scene.vertices[scene.indices[firstIdx + i + 1]];
                    auto& v2 = scene.vertices[scene.indices[firstIdx + i + 2]];
                    Vec3 fn = cross(
                        Vec3{v1.pos[0] - v0.pos[0], v1.pos[1] - v0.pos[1], v1.pos[2] - v0.pos[2]},
                        Vec3{v2.pos[0] - v0.pos[0], v2.pos[1] - v0.pos[1], v2.pos[2] - v0.pos[2]});
                    for (auto* v : {&v0, &v1, &v2}) {
                        v->normal[0] += fn.x; v->normal[1] += fn.y; v->normal[2] += fn.z;
                    }
                }
            }
            computeTangents(scene.vertices, firstVert, vertCount, scene.indices, firstIdx, sm.indexCount, accTan != nullptr);
            if (sm.indexCount >= 3) {
                scene.submeshes.push_back(std::move(sm));
            }
        }
    }

    cgltf_free(data);
}

} // namespace

LoadedScene loadSceneGeometry(const sexcrandr::SceneManifest& manifest) {
    LoadedScene scene;
    appendGlbFile(manifest.boardGlb, MeshRole::BoardTop, scene);
    appendGlbFile(manifest.componentsGlb, MeshRole::Component, scene);
    appendGlbFile(manifest.solderGlb, MeshRole::Solder, scene);
    return scene;
}

} // namespace sexcrandr::wgpu_app
