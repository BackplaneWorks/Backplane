#include "ImGuiWgpu.h"
#include "NativeDialogs.h"
#include "VecMath.h"
#include "Renderer.h"
#include "SceneConfig.h"
#include "Ui.h"
#include "WgpuContext.h"

#ifdef __APPLE__
#include "MacWindowStyle.h"
#endif

#ifndef SDL_MAIN_HANDLED
#define SDL_MAIN_HANDLED
#endif
#include <SDL.h>
#include <imgui.h>
#include <imgui_impl_sdl2.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <sstream>
#include <string>
#include <vector>
#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <fcntl.h>
#include <io.h>
#else
#include <poll.h>
#include <unistd.h>
#endif

#include <stb_image_write.h>

using namespace sexcrandr;
using namespace sexcrandr::wgpu_app;

namespace {

// Preserve single-byte visibility messages for older hosts. New actions
// are newline-delimited and may arrive split across arbitrary pipe reads.
template<class Dispatch>
bool readControls(bool& visible, std::string& line, Dispatch dispatch) {
    for (;;) {
        char ch;
#ifdef _WIN32
        HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
        DWORD available, count;
        if (!PeekNamedPipe(input, nullptr, 0, nullptr, &available, nullptr)) return false;
        if (!available) return true;
        if (!ReadFile(input, &ch, 1, &count, nullptr) || !count) return false;
#else
        pollfd input{STDIN_FILENO, POLLIN, 0};
        if (poll(&input, 1, 0) <= 0) return true;
        if (read(STDIN_FILENO, &ch, 1) != 1) return false;
#endif
        if (line.empty() && (ch == '1' || ch == '0')) visible = ch == '1';
        else if (ch == '\n') {
            if (!line.empty()) dispatch(line);
            line.clear();
        } else if (line.size() < 16384) line += ch;
        else return false;
    }
}

std::vector<uint8_t> readBytes(const std::filesystem::path& p) {
    std::ifstream f(p, std::ios::binary | std::ios::ate);
    if (!f) return {};
    auto sz = f.tellg();
    std::vector<uint8_t> out(static_cast<size_t>(sz));
    f.seekg(0);
    f.read(reinterpret_cast<char*>(out.data()), sz);
    return out;
}

Vec3 hexToLinear(const std::string& hex) {
    if (hex.size() < 7 || hex[0] != '#') return {1.0f, 1.0f, 1.0f};
    unsigned rgb = static_cast<unsigned>(std::stoul(hex.substr(1), nullptr, 16));
    auto lin = [](unsigned u) {
        float c = static_cast<float>(u & 255u) / 255.0f;
        return c <= 0.04045f ? c / 12.92f : std::pow((c + 0.055f) / 1.055f, 2.4f);
    };
    return {lin(rgb >> 16), lin(rgb >> 8), lin(rgb)};
}

void fitBoard(CameraState& cam, const SceneManifest& m, float aspect) {
    float radius = 0.0005f * std::hypot(m.boardSizeX_mm, m.boardSizeZ_mm);
    cam.distanceM = radius * 1.12f *
        std::hypot(1.0f, cam.focalLengthMm * std::min(1.0f, aspect / 1.5f) / 12.0f / std::min(1.0f, aspect));
    cam.targetOffset = {0.0f, (m.boardYTop_mm - m.boardYBot_mm) * 0.0005f, 0.0f};
    cam.autoFocus = true;
}

void applyShotPreset(CameraState& cam, Json& s, const Json& schema, std::string shot,
                     const SceneManifest& m, float aspect) {
    if (!schema["shots"].contains(shot)) shot = "hero";
    s["shot"] = shot;
    s["flip"] = (shot == "bottom");
    s["turntable"] = false;
    const auto& preset = schema["shots"][shot];
    cam.yawDeg = preset[0].get<float>();
    cam.pitchDeg = preset[1].get<float>();
    cam.autoFocus = true;
    cam.focalLengthMm = s["focal"].get<float>();
    if (preset.size() == 2) {
        fitBoard(cam, m, aspect);
        return;
    }
    const float diag = 0.001f * std::hypot(m.boardSizeX_mm, m.boardSizeZ_mm);
    cam.distanceM = diag * preset[2].get<float>();
    s["focal"] = preset[3];
    cam.focalLengthMm = preset[3].get<float>();
    cam.targetOffset = {
        diag * preset[4].get<float>(),
        0.001f * preset[6].get<float>(),
        diag * preset[5].get<float>(),
    };
}

RenderSettings settingsFromJson(const Json& s, const Json& schema,
                                const std::filesystem::path& assetsDir,
                                const WgpuContext& ctx, DeferredRenderer& renderer) {
    RenderSettings rs;
    rs.bgMode = s.value("bg", 0);
    rs.hdriIndex = s.value("hdri", 0);
    rs.toneMode = s.value("tone", 0);
    rs.flipBack = s.value("flip", false);
    rs.showBoard = s.value("body", 0) != 2;
    rs.showComponents = s.value("components", true);
    rs.showSolder = s.value("solder", true);
    rs.showMat = s.value("mat", true);
    rs.showSilkscreen = s.value("silk", true);
    rs.showCopperOnly = s.value("copper", false);
    rs.chromePreview = s.value("chromePreview", false) || s.value("chrome", false);
    rs.realtime = s.value("realtime", false);

    rs.exposure = s.value("exposure", 0.0f);
    rs.keyIntensity = s.value("key", 1.0f);
    rs.envIntensity = s.value("env", 1.0f);
    rs.envRotationDeg = s.value("rotation", 0.0f);
    rs.maskOpacity = s.value("mask", true) ? s.value("opacity", 100.0f) * 0.01f : 0.0f;
    rs.bakedAO = s.value("ao", 0.95f);
    rs.normalStrength = 1.15f * s.value("relief", 1.0f);
    rs.clearCoatScale = s.value("coat", 1.0f);
    rs.roughnessScale = s.value("rough", 1.0f);
    rs.bloomAmount = s.value("bloom", true) ? 0.045f : 0.0f;

    const std::string tintHex = s.value("tint", std::string("#ffffff"));
    rs.maskTint = hexToLinear(tintHex);
    rs.hasCustomTint = (rs.maskTint.x < 0.999f || rs.maskTint.y < 0.999f || rs.maskTint.z < 0.999f);
    size_t finIdx = static_cast<size_t>(std::max(0, s.value("finish", 0)));
    if (schema.contains("finishes") && finIdx < schema["finishes"].size()) {
        const auto& fin = schema["finishes"][finIdx];
        if (fin.size() >= 5 && fin[1].get<std::string>() == tintHex && !fin[4].get<std::string>().empty()) {
            rs.maskBare = hexToLinear(fin[4].get<std::string>());
        } else {
            rs.maskBare = rs.maskTint * 0.55f;
        }
    }

    if (rs.hdriIndex > 0 && schema.contains("hdris") && static_cast<size_t>(rs.hdriIndex) < schema["hdris"].size()) {
        std::string hdrRel = schema["hdris"][rs.hdriIndex][1].get<std::string>();
        auto hdrFile = assetsDir / hdrRel;
        if (!hdrRel.empty() && std::filesystem::is_regular_file(hdrFile)) {
            renderer.loadHdriIfNeeded(ctx, hdrFile);
        } else {
            rs.hdriIndex = 0;
        }
    }

    // Sliders are percentages of the board as drawn in KiCad, also when it lies
    // flipped. KiCad's Y runs along the glTF Z axis, and its height along Y.
    std::array<bool, 3> cut{};
    Vec3 lo{0.0f}, hi{1.0f};
    for (int i = 0; i < 3; ++i) {
        const std::string axis(1, "XZY"[i]);
        cut[i] = s.value("clip" + axis, false);
        lo[i] = s.value("min" + axis, 0.0f) * 0.01f;
        hi[i] = std::max(lo[i], s.value("max" + axis, 100.0f) * 0.01f);
    }
    if (cut[0] || cut[1] || cut[2]) renderer.setCutaway(rs, cut, lo, hi);
    return rs;
}

// Screen-space pan by fractions of the view height, so the board follows the pointer.
void panCamera(CameraState& camera, float aspect, float dx, float dy) {
    const float focalEff = camera.focalLengthMm * std::min(1.0f, aspect / 1.5f);
    const float worldPerHeight = camera.distanceM * 24.0f / std::max(1.0f, focalEff);
    const float yaw = camera.yawDeg * kDeg2Rad;
    const float pitch = std::clamp(camera.pitchDeg, -89.5f, 89.5f) * kDeg2Rad;
    const Vec3 baseEye = camera.targetOffset + Vec3{
        camera.distanceM * std::cos(pitch) * std::sin(yaw),
        camera.distanceM * std::sin(pitch),
        camera.distanceM * std::cos(pitch) * std::cos(yaw),
    };
    const Vec3 baseUp{-std::sin(yaw) * std::sin(pitch), std::cos(pitch),
                      -std::cos(yaw) * std::sin(pitch)};
    const Vec3 camFwd = normalize(camera.targetOffset - baseEye);
    const float roll = camera.rollDeg * kDeg2Rad;
    const Vec3 camRight = normalize(cross(camFwd, baseUp)) * std::cos(roll) + baseUp * std::sin(roll);
    const Vec3 camUp = cross(camRight, camFwd);
    // Drag right (dx>0) -> board moves right -> target moves left (-camRight)
    // Drag down  (dy>0) -> board moves down  -> target moves up   (+camUp)
    camera.targetOffset += (camUp * dy - camRight * dx) * worldPerHeight;
}

// ---- Streamed session (--serve) ----
// Text commands on stdin, one per line. On stdout a `frame` header line is
// followed by that many bytes of JPEG. The hub relays both to a browser.
// With --raw (a window on this machine) the header says `raw` and the bytes are
// the picture's opaque BGRA pixels. A renderer without it goes on with JPEG.
// Other stdout lines carry no bytes: `loaded`, `png ok|failed`, `meta <json>`,
// `prog <samples> <target> <denoised>` and `focused <mm>`.
void writeFrame(std::vector<uint8_t> rgba, uint32_t w, uint32_t h, uint32_t samples,
                const CameraState& cam, const std::string& shot, bool raw) {
    if (raw) {
        for (size_t i = 0; i + 3 < rgba.size(); i += 4) {
            std::swap(rgba[i], rgba[i + 2]);
            rgba[i + 3] = 255;
        }
        std::cout << "raw " << rgba.size() << ' ' << w << ' ' << h << ' ' << samples << ' '
                  << (cam.ortho ? 1 : 0) << ' ' << shot << '\n';
        std::cout.write(reinterpret_cast<const char*>(rgba.data()), static_cast<std::streamsize>(rgba.size()));
        std::cout.flush();
        return;
    }
    std::vector<uint8_t> jpeg;
    jpeg.reserve(w * h / 4);
    stbi_write_jpg_to_func([](void* out, void* bytes, int len) {
        auto* first = static_cast<uint8_t*>(bytes);
        static_cast<std::vector<uint8_t>*>(out)->insert(
            static_cast<std::vector<uint8_t>*>(out)->end(), first, first + len);
    }, &jpeg, static_cast<int>(w), static_cast<int>(h), 4, rgba.data(), samples ? 92 : 78);
    std::cout << "frame " << jpeg.size() << ' ' << w << ' ' << h << ' ' << samples << ' '
              << (cam.ortho ? 1 : 0) << ' ' << shot << '\n';
    std::cout.write(reinterpret_cast<const char*>(jpeg.data()), static_cast<std::streamsize>(jpeg.size()));
    std::cout.flush();
}

// The open scene for the client's inspector. x and y are the KiCad board
// coordinates in mm that `focus` takes.
void writeMeta(const SceneManifest& m, const std::string& adapter) {
    auto mm = [](float v) { return std::round(static_cast<double>(v) * 1000.0) / 1000.0; };
    Json parts = Json::array();
    for (const auto& p : m.components)
        parts.push_back({{"ref", p.ref}, {"val", p.value}, {"fp", p.footprint}, {"layer", p.layer},
                         {"mount", p.mount}, {"dnp", p.dnp}, {"x", mm(p.x)}, {"y", mm(p.y)}, {"rot", mm(p.rotation)}});
    const Json meta{{"board_x_mm", mm(m.boardSizeX_mm)}, {"board_z_mm", mm(m.boardSizeZ_mm)},
                    {"layers", m.layerCount}, {"adapter", adapter}, {"components", std::move(parts)}};
    std::cout << "meta " << meta.dump(-1, ' ', false, Json::error_handler_t::replace) << std::endl;
}

// Every number `val` may set, with the limits of the inspector's sliders.
struct NumberSetting {
    const char* key;
    double min, max;
    bool whole;
};
constexpr NumberSetting kNumbers[] = {
    {"bg", 0, 3, true}, {"tone", 0, 2, true}, {"body", 0, 2, true}, {"resolution", 0, 2, true},
    {"samples", 1, 128, true}, {"env", 0, 2.5, false}, {"rotation", -180, 180, false}, {"key", 0, 5, false},
    {"exposure", -3, 3, false}, {"ao", 0, 2, false}, {"opacity", 0, 100, false}, {"relief", 0, 2.5, false},
    {"coat", 0, 1.5, false}, {"rough", 0.4, 1.8, false}, {"focal", 24, 135, false}, {"aperture", 1.4, 32, false},
    {"focusOffset", -15, 15, false}, {"minX", 0, 100, false}, {"maxX", 0, 100, false}, {"minY", 0, 100, false},
    {"maxY", 0, 100, false}, {"minZ", 0, 100, false}, {"maxZ", 0, 100, false},
};

void setNumber(Json& s, const Json& schema, const std::string& key, double v) {
    if (!std::isfinite(v)) return;
    if (key == "hdri") {
        s[key] = static_cast<int>(std::clamp(std::round(v), 0.0, static_cast<double>(schema["hdris"].size()) - 1.0));
        return;
    }
    for (const auto& n : kNumbers) {
        if (key != n.key) continue;
        v = std::clamp(v, n.min, n.max);
        if (n.whole) s[key] = static_cast<int>(std::lround(v));
        else s[key] = v;
        return;
    }
}

// Depth in metres, along the view axis, of the first drawn surface under (u, v),
// or 0 for none. Focus is a plane, so this is not the length of the ray.
float depthUnder(const SceneBvh& bvh, const CameraState& cam, const RenderSettings& rs, float aspect, float u, float v) {
    // The camera of DeferredRenderer::renderSample, without its jitter.
    const float yaw = cam.yawDeg * kDeg2Rad;
    const float pitch = std::clamp(cam.pitchDeg, -89.9f, 89.9f) * kDeg2Rad;
    const float roll = cam.rollDeg * kDeg2Rad;
    const Vec3 back{std::cos(pitch) * std::sin(yaw), std::sin(pitch), std::cos(pitch) * std::cos(yaw)};
    const Vec3 baseUp{-std::sin(yaw) * std::sin(pitch), std::cos(pitch), -std::cos(yaw) * std::sin(pitch)};
    const Vec3 fwd = -back;
    const Vec3 right = normalize(cross(fwd, baseUp)) * std::cos(roll) + baseUp * std::sin(roll);
    const Vec3 up = cross(right, fwd);
    const float tanHalf = 12.0f / std::max(1.0f, cam.focalLengthMm * std::min(1.0f, aspect / 1.5f));
    const Vec3 across = (right * ((2.0f * u - 1.0f) * aspect) + up * (1.0f - 2.0f * v)) * tanHalf;
    Vec3 origin = cam.targetOffset + back * cam.distanceM;
    Vec3 dir = fwd; // one unit along it is one metre of depth, also with `across` added
    if (cam.ortho) origin += across * cam.distanceM;
    else dir += across;

    float from = std::max(0.002f, cam.distanceM * 0.02f);
    // Look through what the cutaway or a hidden layer removed.
    for (int i = 0; i < 256; ++i) {
        const RayHit hit = bvh.intersect(origin, dir, from);
        if (!hit.hit) return 0.0f;
        const Vec3 p = origin + dir * hit.t;
        const auto role = static_cast<MeshRole>(bvh.triangles[hit.triIdx].role);
        bool drawn = role == MeshRole::Component ? rs.showComponents
                   : role == MeshRole::Solder    ? rs.showSolder
                                                 : rs.showBoard;
        for (int k = 0; k < 3; ++k)
            if (rs.clipMax[k] > rs.clipMin[k] && (p[k] < rs.clipMin[k] || p[k] > rs.clipMax[k])) drawn = false;
        if (drawn) return hit.t;
        from = hit.t + 1e-6f;
    }
    return 0.0f;
}

int serve(WgpuContext& ctx, DeferredRenderer& renderer, SceneManifest manifest, const Json& schema, Json s,
          const std::filesystem::path& assetsDir, const CliOptions& cli, bool raw) {
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    using Clock = std::chrono::steady_clock;
    const char* swEnv = std::getenv("SEXCRANDR_SOFTWARE");
    const bool software = swEnv && swEnv[0] != '\0' && std::string_view(swEnv) != "0";
    uint32_t w = static_cast<uint32_t>(cli.width), h = static_cast<uint32_t>(cli.height);
    auto aspect = [&] { return static_cast<float>(w) / static_cast<float>(std::max(1u, h)); };
    CameraState cam;
    applyShotPreset(cam, s, schema, cli.shot, manifest, aspect());
    renderer.resize(ctx, w, h);
    writeMeta(manifest, ctx.adapterName);

    bool visible = true, moved = true, tracing = false, done = false;
    auto lastInput = Clock::now();
    auto syncCamera = [&] {
        cam.focalLengthMm = s.value("focal", 85.0f);
        cam.fstop = s.value("aperture", 18.0f);
        cam.focusOffsetMm = s.value("focusOffset", 0.0f);
        cam.ortho = s.value("ortho", false);
        cam.dofEnabled = s.value("dof", true) && !cam.ortho;
    };
    auto act = [&](const std::string& line) {
        std::istringstream in(line);
        std::string op;
        in >> op;
        float x = 0, y = 0, z = 0;
        // Several commands may arrive before the next picture.
        syncCamera();
        if (op == "orbit" && in >> x >> y) {
            cam.yawDeg = std::remainder(cam.yawDeg - x * 0.35f, 360.0f);
            cam.pitchDeg = std::clamp(cam.pitchDeg + y * 0.30f, -89.5f, 89.5f);
            s["shot"] = "custom";
            s["turntable"] = false;
        } else if (op == "roll" && in >> x && std::isfinite(x)) {
            cam.rollDeg = std::remainder(cam.rollDeg + x * 0.35f, 360.0f);
            s["shot"] = "custom";
        } else if (op == "cw" || op == "ccw") {
            cam.yawDeg = std::remainder(cam.yawDeg + (op == "cw" ? 90.0f : -90.0f), 360.0f);
            s["shot"] = "custom";
        } else if (op == "exposure" && in >> x && std::isfinite(x)) {
            s["exposure"] = std::clamp(x, -4.0f, 4.0f);
        } else if (op == "aperture" && in >> x && std::isfinite(x)) {
            s["aperture"] = std::clamp(x, 1.4f, 32.0f);
        } else if (op == "background" && in >> x) {
            setNumber(s, schema, "bg", x);
        } else if (op == "val") {
            std::string key;
            double number = 0;
            if (!(in >> key >> number)) return;
            setNumber(s, schema, key, number);
        } else if (op == "str") {
            std::string key, value;
            in >> key >> value;
            if (key != "tint" || value.size() != 7 || value[0] != '#' ||
                value.find_first_not_of("0123456789abcdefABCDEF", 1) != std::string::npos) return;
            s["tint"] = value;
            s["finish"] = static_cast<int>(schema["finishes"].size()) - 1;
        } else if (op == "finish" && in >> x && std::isfinite(x)) {
            const auto& finishes = schema["finishes"];
            const int last = static_cast<int>(finishes.size()) - 1;
            const int i = static_cast<int>(std::clamp(std::round(x), 0.0f, static_cast<float>(last)));
            s["finish"] = i;
            // The last one is the custom tint: it keeps the surface as it is.
            if (i < last) {
                s["tint"] = finishes[i][1];
                s["coat"] = finishes[i][2];
                s["rough"] = finishes[i][3];
            }
        } else if (op == "pan" && in >> x >> y) {
            panCamera(cam, aspect(), x, y);
            s["shot"] = "custom";
            s["turntable"] = false;
        } else if (op == "zoom" && in >> z >> x >> y && z > 0.0f) {
            // Zoom by z about (x, y), measured from the centre in view heights.
            const float before = cam.distanceM;
            cam.distanceM = std::clamp(before / z, 0.005f, 8.0f);
            const float shift = 1.0f - before / cam.distanceM;
            panCamera(cam, aspect(), x * shift, y * shift);
        } else if (op == "shot") {
            std::string name;
            in >> name;
            cam.rollDeg = 0;
            applyShotPreset(cam, s, schema, name, manifest, aspect());
        } else if (op == "fit") {
            fitBoard(cam, manifest, aspect());
        } else if (op == "flip") {
            s["flip"] = !s.value("flip", false);
            cam.autoFocus = true;
        } else if (op == "focus" && in >> x >> y && std::isfinite(x) && std::isfinite(y)) {
            // KiCad board millimetres, on the side that faces up now.
            const bool flip = s.value("flip", false);
            cam.targetOffset = renderer.assemblyMatrix(flip).transformPoint(
                Vec3{x, flip ? manifest.boardYBot_mm : manifest.boardYTop_mm, y} * 0.001f);
            float reach = 0.06f;
            for (const auto& p : manifest.components) {
                // A part too large for the usual distance is shown whole.
                if (std::hypot(p.x - x, p.y - y) < 0.01f && p.bottom() == flip)
                    reach = std::max(reach, std::hypot(p.bounds[2] - p.bounds[0], p.bounds[3] - p.bounds[1]) *
                                              cam.focalLengthMm / 15000.0f);
            }
            cam.distanceM = std::min(cam.distanceM, reach);
            cam.autoFocus = true;
            s["shot"] = "custom";
        } else if (op == "clickfocus" && in >> x >> y && std::isfinite(x) && std::isfinite(y)) {
            const RenderSettings rs = settingsFromJson(s, schema, assetsDir, ctx, renderer);
            renderer.ensureBvhForFlip(ctx, rs.flipBack);
            const float depth = depthUnder(renderer.bvh(), cam, rs, aspect(), x, y);
            cam.autoFocus = depth <= 0.0f;
            if (depth > 0.0f) {
                cam.focusDistanceM = depth;
                std::cout << "focused " << depth * 1000.0f << std::endl;
            }
        } else if (op == "set") {
            std::string key;
            int on = 0;
            if (!(in >> key >> on) || !s.contains(key) || !s[key].is_boolean()) return;
            s[key] = on != 0;
            // A clicked focus distance holds for that side of the board only.
            if (key == "flip" || (key == "clickFocus" && !on)) cam.autoFocus = true;
        } else if (op == "size" && in >> x >> y) {
            w = static_cast<uint32_t>(std::clamp(x, 128.0f, 2560.0f));
            h = static_cast<uint32_t>(std::clamp(y, 128.0f, 1600.0f));
            renderer.resize(ctx, w, h);
        } else if (op == "load") {
            auto next = loadManifest(line.substr(5));
            if (!renderer.loadScene(ctx, next, assetsDir)) throw std::runtime_error("Invalid replacement scene");
            manifest = std::move(next);
            std::cout << "loaded" << std::endl;
            writeMeta(manifest, ctx.adapterName);
        } else if (op == "png") {
            // Full quality still from the live camera.
            RenderSettings rs = settingsFromJson(s, schema, assetsDir, ctx, renderer);
            rs.pathtrace = rs.useOidn = true;
            rs.realtime = false;
            if (s.value("transparent", false)) rs.bgMode = 3;
            uint32_t pngW = 2400, pngH = 1600;
            const size_t resolution = static_cast<size_t>(std::max(0, s.value("resolution", 1)));
            if (schema.contains("resolutions") && resolution < schema["resolutions"].size()) {
                pngW = schema["resolutions"][resolution][0].get<uint32_t>();
                pngH = schema["resolutions"][resolution][1].get<uint32_t>();
            }
            const int samples = software ? 4 : std::max(64, s.value("samples", 32));
            const bool ok = renderer.renderStillToPng(ctx, cam, rs, pngW, pngH, samples, line.substr(4));
            std::cout << "png " << (ok ? "ok" : "failed") << std::endl;
            renderer.resize(ctx, w, h);
        } else {
            return;
        }
        moved = true;
        lastInput = Clock::now();
    };

    auto realtimeFrame = [&] {
        RenderSettings rs = settingsFromJson(s, schema, assetsDir, ctx, renderer);
        rs.realtime = true;
        renderer.resetAccumulation();
        renderer.renderSample(ctx, cam, rs, renderer.offscreenView(), true);
        writeFrame(renderer.readOffscreen(ctx), w, h, 0, cam, s.value("shot", std::string("custom")), raw);
        moved = tracing = done = false;
    };

    std::string control;
    bool spinning = false;
    Clock::time_point lastSpin{}, lastProg{};
    while (readControls(visible, control, act)) {
        syncCamera();
        if (s.value("turntable", false) && visible) {
            const auto now = Clock::now();
            const float dt = std::chrono::duration<float>(now - lastSpin).count();
            if (spinning && dt < 1.0f / 30.0f) {
                SDL_Delay(2);
                continue;
            }
            // Start from rest, and do not jump after a long picture.
            if (spinning) cam.yawDeg = std::remainder(cam.yawDeg + 24.0f * std::min(dt, 0.25f), 360.0f);
            spinning = true;
            lastSpin = now;
            realtimeFrame();
            continue;
        }
        spinning = false;
        if (moved) {
            realtimeFrame();
            done = s.value("realtime", false);
            continue;
        }
        const bool still = Clock::now() - lastInput > std::chrono::milliseconds(180);
        if (done || !still || !renderer.pollBvh(ctx, s.value("flip", false))) {
            SDL_Delay(done ? 8 : 3);
            continue;
        }
        RenderSettings rs = settingsFromJson(s, schema, assetsDir, ctx, renderer);
        rs.pathtrace = rs.useOidn = true;
        if (!tracing) {
            renderer.resetAccumulation();
            tracing = true;
        }
        renderer.renderSample(ctx, cam, rs, renderer.offscreenView(), true);
        // Fence each sample so new input never waits behind a queue of them.
        wgpuDevicePoll(ctx.device, true, nullptr);
        const uint32_t n = renderer.sampleCount();
        const uint32_t target = software ? 4u : static_cast<uint32_t>(std::clamp(s.value("samples", 32), 1, 128));
        const bool picture = n >= target || n == 4 || n % 12 == 0;
        // Fast samples would only flood the client with counts it cannot show.
        if (picture || Clock::now() - lastProg > std::chrono::milliseconds(80)) {
            lastProg = Clock::now();
            std::cout << "prog " << n << ' ' << target << " 0" << std::endl;
        }
        if (n >= target) {
            // Denoising takes a while: the last count is out before it starts.
            if (renderer.denoiseAccumulated(ctx)) {
                renderer.presentAccumulated(ctx, renderer.offscreenView());
                std::cout << "prog " << n << ' ' << target << " 1" << std::endl;
            }
            done = true;
        }
        if (picture) writeFrame(renderer.readOffscreen(ctx), w, h, n, cam, s.value("shot", std::string("custom")), raw);
    }
    return 0;
}

} // namespace

int main(int argc, char** argv) {
    try {
        // Parse extra Stage 2 flags cleanly alongside standard SceneConfig::parseCli
        bool flagPathtrace = false;
        bool flagRtIndirect = false;
        bool flagOidn = false;
        bool flagServe = false, flagRaw = false;
        std::string customAssetsDir;
        std::string customShadersDir;
        std::vector<char*> filteredArgv;
        filteredArgv.push_back(argv[0]);
        for (int i = 1; i < argc; ++i) {
            std::string a = argv[i];
            if (a == "--pathtrace") { flagPathtrace = true; continue; }
            if (a == "--rt") { flagRtIndirect = true; continue; }
            if (a == "--oidn") { flagOidn = true; continue; }
            if (a == "--serve") { flagServe = true; continue; }
            if (a == "--raw") { flagRaw = true; continue; }
            if (a == "--assets" && i + 1 < argc) { customAssetsDir = argv[++i]; continue; }
            if (a == "--shaders" && i + 1 < argc) { customShadersDir = argv[++i]; continue; }
            filteredArgv.push_back(argv[i]);
        }

        CliOptions cli = parseCli(static_cast<int>(filteredArgv.size()), filteredArgv.data());
        if (cli.sceneJsonPath.empty()) {
            std::cerr << "Usage: sexcrandr_wgpu --scene <scene.json> [--headless --out out.png] "
                         "[--shot hero|closeup|macro|top|bottom|...] [--width W] [--height H] "
                         "[--samples N] [--pathtrace] [--rt] [--oidn] [--serve [--raw]]\n";
            return 1;
        }

        const auto exeDir = std::filesystem::weakly_canonical(argv[0]).parent_path();
        const char* envAssets = std::getenv("SEXCRANDR_ASSETS_DIR");
        std::filesystem::path assetsDir;
        if (!customAssetsDir.empty()) {
            assetsDir = std::filesystem::path(customAssetsDir);
        } else if (envAssets && envAssets[0] != '\0' && std::filesystem::is_directory(envAssets)) {
            assetsDir = std::filesystem::path(envAssets);
        } else if (std::filesystem::is_directory(exeDir / "sexcrandr-assets")) {
            assetsDir = exeDir / "sexcrandr-assets";
        } else if (std::filesystem::is_directory(exeDir / "assets")) {
            assetsDir = exeDir / "assets";
        } else {
            assetsDir = std::filesystem::path(SEXCRANDR_ASSETS_DIR);
        }
        std::filesystem::path shadersDir = !customShadersDir.empty()
            ? std::filesystem::path(customShadersDir)
            : (std::filesystem::is_directory(assetsDir / "shaders")
                   ? (assetsDir / "shaders")
                   : std::filesystem::path(SEXCRANDR_SHADERS_DIR));

        SceneManifest manifest = loadManifest(cli.sceneJsonPath);
        Json schema = readJson(assetsDir / "ui_schema.json");
        Json s = schema["defaults"];
        if (cli.studio == "light") s["bg"] = 1;
        else if (cli.studio == "kicad") s["bg"] = 2;
        else if (cli.studio == "transparent") s["bg"] = 3;
        if (!cli.hdri.empty() && schema.contains("hdris")) {
            auto lowerStr = [](std::string v) {
                for (auto& c : v) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
                return v;
            };
            std::string q = lowerStr(cli.hdri);
            for (size_t i = 0; i < schema["hdris"].size(); ++i) {
                std::string label = lowerStr(schema["hdris"][i][0].get<std::string>());
                std::string file = lowerStr(schema["hdris"][i][1].get<std::string>());
                if (label == q || std::to_string(i) == q ||
                    label.find(q) != std::string::npos || (!file.empty() && file.find(q) != std::string::npos)) {
                    s["hdri"] = static_cast<int>(i);
                    break;
                }
            }
        }
        if (!cli.finish.empty() && schema.contains("finishes")) {
            for (size_t i = 0; i < schema["finishes"].size(); ++i) {
                std::string fname = schema["finishes"][i][0].get<std::string>();
                if (fname == cli.finish || std::to_string(i) == cli.finish) {
                    s["finish"] = static_cast<int>(i);
                    s["tint"] = schema["finishes"][i][1];
                    break;
                }
            }
        }
        if (cli.hasFstop) s["aperture"] = cli.fstop;
        if (cli.hasExposure) s["exposure"] = cli.exposure;
        s["dof"] = cli.dof;
        s["solder"] = cli.solder;
        s["mat"] = cli.mat;
        s["ortho"] = cli.ortho;
        s["realtime"] = cli.realtime;

        // =================== HEADLESS MODE ===================
        if (cli.headless || flagServe) {
            auto t0 = std::chrono::steady_clock::now();
            WgpuContext ctx;
            if (!ctx.init(nullptr, cli.width, cli.height, true)) {
                std::cerr << "[sexcrandr_wgpu] Failed to initialize headless WebGPU device\n";
                return 2;
            }
            DeferredRenderer renderer;
            if (!renderer.init(ctx, assetsDir, shadersDir, WGPUTextureFormat_RGBA8Unorm)) {
                std::cerr << "[sexcrandr_wgpu] Failed to initialize deferred pipelines\n";
                return 3;
            }
            if (!renderer.loadScene(ctx, manifest, assetsDir)) {
                return 4;
            }

            if (flagServe) return serve(ctx, renderer, std::move(manifest), schema, std::move(s), assetsDir, cli, flagRaw);

            std::vector<std::string> shots = cli.shots;
            if (shots.empty()) shots.push_back(cli.shot);
            const int spp = cli.samples > 0 ? cli.samples : 32;
            const float aspect = static_cast<float>(cli.width) / static_cast<float>(std::max(1, cli.height));

            for (const auto& shot : shots) {
                CameraState cam;
                applyShotPreset(cam, s, schema, shot, manifest, aspect);
                if (cli.hasYaw) cam.yawDeg = cli.yawDeg;
                if (cli.hasPitch) cam.pitchDeg = cli.pitchDeg;
                cam.fstop = s.value("aperture", 18.0f);
                cam.dofEnabled = cli.dof && !cli.ortho;
                cam.ortho = cli.ortho;
                cam.focusOffsetMm = cli.focusOffsetMm;

                RenderSettings rs = settingsFromJson(s, schema, assetsDir, ctx, renderer);
                rs.pathtrace = flagPathtrace;
                rs.rtIndirect = flagRtIndirect;
                rs.useOidn = flagOidn;

                std::filesystem::path outPath = !cli.outDir.empty()
                    ? (std::filesystem::path(cli.outDir) / (shot + ".png"))
                    : std::filesystem::path(cli.outPngPath);

                auto ts = std::chrono::steady_clock::now();
                if (!renderer.renderStillToPng(ctx, cam, rs, static_cast<uint32_t>(cli.width),
                                               static_cast<uint32_t>(cli.height), spp, outPath)) {
                    std::cerr << "[sexcrandr_wgpu] Failed to write " << outPath << "\n";
                    return 5;
                }
                auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(
                    std::chrono::steady_clock::now() - ts).count();
                std::cout << "[sexcrandr_wgpu] Captured " << cli.width << "x" << cli.height
                          << " (" << spp << " spp) -> " << outPath.string() << " (" << ms << " ms)\n";
            }
            auto totMs = std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::steady_clock::now() - t0).count();
            std::cout << "[sexcrandr_wgpu] Total elapsed: " << totMs << " ms\n";
            return 0;
        }

        // =================== INTERACTIVE SDL2 + PURE IMGUI MODE ===================
        if (SDL_Init(SDL_INIT_VIDEO | SDL_INIT_TIMER) != 0) {
            std::cerr << "SDL_Init failed: " << SDL_GetError() << "\n";
            return 2;
        }
        uint32_t winFlags = SDL_WINDOW_RESIZABLE | SDL_WINDOW_ALLOW_HIGHDPI;
        // The host adopts the unmapped SDL window by PID, then owns placement and focus.
        const bool embedded = std::getenv("BACKPLANE_SEXCRANDR_EMBED") != nullptr;
        if (embedded) {
            winFlags |= SDL_WINDOW_HIDDEN | SDL_WINDOW_BORDERLESS;
            s["embedded"] = true;
            if (const char* labels = std::getenv("BACKPLANE_STUDIO_LABELS")) {
                auto names = Json::parse(labels, nullptr, false);
                if (names.is_object()) schema["labels"].update(names);
            }
            s["inspector"] = false;
            s["hud"] = false;
        }
        std::string title = "SexyRendr (wgpu) — " + manifest.boardName;
        SDL_Window* window = SDL_CreateWindow(title.c_str(), SDL_WINDOWPOS_CENTERED, SDL_WINDOWPOS_CENTERED,
                                              cli.width, cli.height, winFlags);
        if (!window) {
            std::cerr << "SDL_CreateWindow failed: " << SDL_GetError() << "\n";
            SDL_Quit();
            return 2;
        }
#ifdef __APPLE__
        MacWindowChrome macChrome = configureStyledWindow(window);
#endif
        const auto startup = std::chrono::steady_clock::now();
        auto phase = [&](const char* name) {
            if (embedded && std::getenv("BACKPLANE_STUDIO_TIMING"))
                std::cout << "startup " << name << " " <<
                    std::chrono::duration<double,std::milli>(std::chrono::steady_clock::now()-startup).count()
                    << " ms" << std::endl;
        };
        if (embedded) std::cout << "window" << std::endl;
        int fbW = cli.width, fbH = cli.height;
        SDL_GetWindowSizeInPixels(window, &fbW, &fbH);

        WgpuContext ctx;
        DeferredRenderer renderer;
        renderer.prefetchScene(manifest);
        if (!ctx.init(window, fbW, fbH, false)) {
            std::cerr << "[sexcrandr_wgpu] WebGPU init failed\n";
            SDL_DestroyWindow(window);
            SDL_Quit();
            return 3;
        }
        phase("device");
        const bool initialized = renderer.init(ctx, assetsDir, shadersDir, ctx.surfaceFormat);
        phase("raster");
        if (!initialized || !renderer.loadScene(ctx, manifest, assetsDir)) {
            SDL_DestroyWindow(window);
            SDL_Quit();
            return 4;
        }
        renderer.resize(ctx, static_cast<uint32_t>(fbW), static_cast<uint32_t>(fbH));

        phase("scene");
        IMGUI_CHECKVERSION();
        ImGui::CreateContext();
        if (embedded) ImGui::GetIO().IniFilename = nullptr;
        ImGui_ImplSDL2_InitForOther(window);

        Ui ui;
        ui.setup(schema);
        int winW = cli.width, winH = cli.height;
        SDL_GetWindowSize(window, &winW, &winH);
        float dpiScale = winW > 0 ? static_cast<float>(fbW) / static_cast<float>(winW) : 1.0f;
        ui.addFonts(readBytes(assetsDir / "fonts/Roboto.ttf"),
                    readBytes(assetsDir / "fonts/RobotoMono.ttf"), dpiScale);
#ifdef __APPLE__
        ui.trafficLightInset = macChrome.leftInset;
        if (macChrome.stripHeight > 0.0f) ui.topStripHeight = macChrome.stripHeight;
        if (macChrome.centerY > 0.0f) ui.topStripCenterY = macChrome.centerY;
#endif

        ImGuiWgpu imguiWgpu;
        imguiWgpu.init(ctx, ctx.surfaceFormat);
        phase("ui");

        CameraState cam;
        applyShotPreset(cam, s, schema, cli.shot, manifest, static_cast<float>(fbW) / std::max(1, fbH));
        if (cli.hasYaw) cam.yawDeg = cli.yawDeg;
        if (cli.hasPitch) cam.pitchDeg = cli.pitchDeg;
        cam.fstop = s.value("aperture", 18.0f);
        cam.dofEnabled = cli.dof && !cli.ortho;

        // Inspector input is processed after rendering. Keep one more
        // frame scheduled so a realtime change is visible even at rest.
        bool edited = false;
        ui.edited = [&](const std::string&) { edited = true; renderer.resetAccumulation(); };

#ifdef __APPLE__
        struct DragHitCtx {
            float stripH = 38.0f;
            float minX = 0.0f;
            float maxX = 0.0f;
        } hitCtx;
        hitCtx.stripH = ui.topStripHeight;
        SDL_SetWindowHitTest(
            window,
            [](SDL_Window*, const SDL_Point* pt, void* data) -> SDL_HitTestResult {
                const auto* h = static_cast<const DragHitCtx*>(data);
                if (pt->y >= 0 && pt->y <= static_cast<int>(h->stripH) &&
                    pt->x >= static_cast<int>(h->minX) && pt->x <= static_cast<int>(h->maxX)) {
                    return SDL_HITTEST_DRAGGABLE;
                }
                return SDL_HITTEST_NORMAL;
            },
            &hitCtx);
#endif

        bool running = true;
        std::string drag = "none";
        std::vector<std::string> drags{"rotate", "pan", "pan", "pan", "rotate", "rotate"};
        std::vector<std::string> wheels{"zoom", "zoom", "zoom", "zoom"};
        float direction = 1;
        int lastMx = 0, lastMy = 0;
        bool prevRtMode = s.value("realtime", false);
        bool prevWasDeferred = true;
        auto prevFrameTime = std::chrono::steady_clock::now();
        float smoothedMs = 16.67f;
        float shownFps = 60.0f;
        float shownMs = 16.67f;
        float fpsUpdateAccum = 1.0f;

        auto offset = [&](CameraState& camera, float dx, float dy) {
            // True 1:1 cursor-locked screen-space pan (exact match to Filament camera basis)
            int curW = 0, curH = 0;
            SDL_GetWindowSize(window, &curW, &curH);
            const float aspect = static_cast<float>(std::max(1, curW)) /
                                 static_cast<float>(std::max(1, curH));
            panCamera(camera, aspect, dx / std::max(1, curH), dy / std::max(1, curH));
        };
        struct Viewport { float cx, cy, scale; };
        auto viewport = [&] {
            int w, h;
            SDL_GetWindowSize(window, &w, &h);
            const float size = embedded && s.value("inspector", false) ? Ui::drawerSize(w,h) : 0.f;
            const float width = Ui::bottomDrawer(w) ? w : w-size;
            const float height = Ui::bottomDrawer(w) ? h-size : h;
            return Viewport{width/2, height/2, std::min(float(w), 1.5f*h) /
                std::max(1.f, std::min(width, 1.5f*height))};
        };
        auto pan = [&](float x, float y) {
            const float scale = viewport().scale;
            offset(cam, x*scale, y*scale);
        };
        bool live = !embedded && std::getenv("BACKPLANE_STUDIO_LIVE") != nullptr;
        bool firstFrame = true, tracing = false;
        auto handleAction = [&](const std::string& act) {
            edited = true;
            const float curAspect = static_cast<float>(fbW) / static_cast<float>(std::max(1, fbH));
            std::string k = act;
            if (k.rfind("shot:", 0) == 0) k = k.substr(5);

            if (embedded && k.rfind("bindings ", 0) == 0) {
                auto cfg = Json::parse(k.substr(9), nullptr, false);
                if (cfg.is_object() && cfg["drag"].size() == 6 && cfg["wheel"].size() == 4) {
                    drags = cfg["drag"].get<std::vector<std::string>>();
                    wheels = cfg["wheel"].get<std::vector<std::string>>();
                    if (drags[3] == "none") drags[3] = "pan";
                    ImGui::GetIO().FontGlobalScale = std::clamp(cfg.value("scale", 1.f), .8f, 1.6f);
                    direction = cfg.value("invert", false) ? -1 : 1;
                }
                return;
            }
            if ((embedded || live) && k.rfind("load ", 0) == 0) {
                auto path = k.substr(5);
                auto next = loadManifest(path);
                if (!renderer.loadScene(ctx, next, assetsDir))
                    throw std::runtime_error("Invalid replacement scene");
                const bool reload = !next.boardFile.empty() && next.boardFile == manifest.boardFile;
                manifest = std::move(next);
                cli.sceneJsonPath = path;
                firstFrame = true;
                tracing = false;
                // loadScene resets GPU accumulation. Keep the live camera,
                // projection, focus and inspector edits for a save of this PCB.
                if (reload) return;
                k = "hero";
            }
            if (embedded && (k == "inspector" || k == "hud")) {
                bool open = !s.value("inspector", false);
                s["hud"] = s["inspector"] = open;
                ui.openTab = -1;
                renderer.resetAccumulation();
            } else if (schema.contains("shots") && schema["shots"].contains(k)) {
                cam.rollDeg = 0;
                applyShotPreset(cam, s, schema, k, manifest, curAspect);
                renderer.resetAccumulation();
            } else if (k == "cw" || k == "ccw") {
                cam.yawDeg += (k == "cw" ? 90.0f : -90.0f);
                s["shot"] = "custom";
                renderer.resetAccumulation();
            } else if (k == "fit") {
                fitBoard(cam, manifest, curAspect);
                renderer.resetAccumulation();
            } else if (k == "flip") {
                s["flip"] = !s.value("flip", false);
                cam.autoFocus = true;
                renderer.resetAccumulation();
            } else if (k == "studio" || k == "inspect") {
                s["hud"] = true;
                s["inspector"] = true;
                ui.openTab = (k == "studio") ? 0 : 2;
            } else if (k == "export" || k == "copy") {
                std::string boardStem = "pcb";
                if (!cli.sceneJsonPath.empty()) {
                    auto parent = std::filesystem::path(cli.sceneJsonPath).parent_path();
                    if (!manifest.boardName.empty()) {
                        boardStem = std::filesystem::path(manifest.boardName).stem().string();
                    } else if (!parent.empty()) {
                        boardStem = parent.filename().string();
                    }
                }
                const std::string shotTag = s.value("shot", std::string("hero"));
                const std::string suggestedName = boardStem + "_" + shotTag + ".png";
                const char* tmp = std::getenv("BACKPLANE_STUDIO_COPY");
                if (embedded && !tmp) {
                    std::cout << "failed" << std::endl;
                    return;
                }
                const bool directCopy = !embedded && k == "copy";
                std::optional<std::filesystem::path> chosenPath;
                if (embedded) chosenPath = tmp;
                else if (!directCopy) chosenPath = savePngDialog(window, suggestedName, "Export Studio PNG");
                if (!directCopy && !chosenPath) {
                    ui.pushDebugMessage("Export cancelled", IM_COL32(180, 192, 210, 220), 2.5f, "export");
                } else {
                    if (embedded) std::cout << "busy" << std::endl;
                    RenderSettings expRs = settingsFromJson(s, schema, assetsDir, ctx, renderer);
                    expRs.pathtrace = true;
                    expRs.useOidn = true;
                    expRs.realtime = false;
                    if (s.value("transparent", false)) expRs.bgMode = 3;
                    uint32_t expW = 2400, expH = 1600;
                    const int resIdx = s.value("resolution", 1);
                    if (schema.contains("resolutions") && resIdx >= 0 &&
                        resIdx < static_cast<int>(schema["resolutions"].size())) {
                        expW = schema["resolutions"][resIdx][0].get<uint32_t>();
                        expH = schema["resolutions"][resIdx][1].get<uint32_t>();
                    }
                    const int expSpp = std::max(64, s.value("samples", 32));
                    std::vector<uint8_t> png;
                    const bool saved = renderer.renderStillToPng(ctx, cam, expRs, expW, expH, expSpp,
                                                                 chosenPath.value_or(""), directCopy ? &png : nullptr);
                    renderer.resize(ctx, static_cast<uint32_t>(fbW), static_cast<uint32_t>(fbH));
                    if (embedded) std::cout << (saved ? (k == "copy" ? "copied" : "snapshot") : "failed") << std::endl;
                    if (directCopy) {
                        const bool copied = saved && copyPng(window, png);
                        const char* message = copied ? "Copied" : saved ? "Clipboard unavailable" : "Render failed";
                        ui.pushDebugMessage(message, copied ? IM_COL32(94, 224, 212, 245) : IM_COL32(255, 118, 118, 245),
                                            copied ? 1.5f : 4.0f, "copy");
                    } else if (saved) {
                        const std::string fname = chosenPath->filename().string();
                        ui.notice = "Saved " + chosenPath->string();
                        ui.pushDebugMessage("Exported " + fname + " (" + std::to_string(expW) + "x" +
                                                std::to_string(expH) + ", " + std::to_string(expSpp) + " spp)",
                                            IM_COL32(94, 224, 212, 245), 5.0f, "export");
                    } else {
                        ui.notice = "Failed to save " + chosenPath->string();
                        ui.pushDebugMessage("Export failed: " + chosenPath->filename().string(),
                                            IM_COL32(255, 118, 118, 245), 5.0f, "export");
                    }
                }
            } else if (s.contains(k) && s[k].is_boolean()) {
                s[k] = !s[k].get<bool>();
                if (k == "realtime") {
                    ui.pushDebugMessage(s[k].get<bool>() ? "Realtime mode enabled" : "Pathtracing enabled",
                                        IM_COL32(246, 214, 92, 245), 3.0f, "mode");
                }
                if (k == "measure" && s.value(k, false)) {
                    s["hud"] = true;
                    s["inspector"] = true;
                    ui.openTab = 2;
                }
                renderer.resetAccumulation();
            }
        };

        std::string control, lastState, lastStatus;
        bool visible = !embedded;
        bool converged = false, resting = false;
        const bool timing = std::getenv("BACKPLANE_STUDIO_TIMING") != nullptr;
        uint64_t frames = 0;
        // Menus, tooltips and queued clicks take the panel a few frames after an input.
        constexpr auto kSettle = std::chrono::milliseconds(300);
        std::chrono::steady_clock::time_point awake{};
        while (running) {
            // Detached windows keep their own event loop and survive hub EOF.
            if (!embedded) {
                const bool shown = visible;
                bool told = false;
                if (live && !readControls(visible, control, [&](const auto& cmd) {
                    handleAction(cmd);
                    told = true;
                })) {
                    live = false;
                    visible = true;
                }
                if (told || shown != visible) awake = std::chrono::steady_clock::now() + kSettle;
                // Rest once the last sample and its messages are drawn. The timeout only
                // looks at the control pipe and at whether a message begins to fade.
                else if (converged && !(visible && ui.fading())) {
                    const auto slept = std::chrono::steady_clock::now();
                    if (!resting && timing) std::cout << "rest " << frames << std::endl;
                    resting = true;
                    const bool event = SDL_WaitEventTimeout(nullptr, 24);
                    prevFrameTime += std::chrono::steady_clock::now() - slept;
                    if (!event) continue;
                }
                resting = converged = false;
            }
            if (embedded) {
                bool shown = visible;
                if (!readControls(shown, control, [&](const auto& cmd) {
                    handleAction(cmd);
                    converged = false;
                })) break;
                if (!shown) {
                    visible = false;
                    drag = "none";
                    SDL_Delay(8);
                    continue;
                }
                // Sleep without acquiring a surface after the last sample.
                // The timeout only checks the control pipe, it never redraws.
                if (visible && converged && !SDL_WaitEventTimeout(nullptr, 24)) continue;
                visible = true;
                converged = false;
            }
            auto now = std::chrono::steady_clock::now();
            const float dt = std::chrono::duration<float>(now - prevFrameTime).count();
            prevFrameTime = now;

            SDL_Event ev;
            while (SDL_PollEvent(&ev)) {
                ImGui_ImplSDL2_ProcessEvent(&ev);
                if (!embedded) awake = std::chrono::steady_clock::now() + kSettle;
                if (ev.type == SDL_QUIT) running = false;
                else if (ev.type == SDL_WINDOWEVENT &&
                         (ev.window.event == SDL_WINDOWEVENT_SIZE_CHANGED ||
                          ev.window.event == SDL_WINDOWEVENT_RESIZED)) {
                    SDL_GetWindowSizeInPixels(window, &fbW, &fbH);
                    if (fbW > 0 && fbH > 0) {
                        ctx.resizeSurface(fbW, fbH);
                        renderer.resize(ctx, static_cast<uint32_t>(fbW), static_cast<uint32_t>(fbH));
                    }
                } else if (ev.type == SDL_MOUSEBUTTONUP ||
                           (ev.type == SDL_WINDOWEVENT && ev.window.event == SDL_WINDOWEVENT_FOCUS_LOST)) {
                    drag = "none";
                } else if (ev.type == SDL_KEYDOWN && !ImGui::GetIO().WantCaptureKeyboard) {
                    if (embedded && (ev.key.keysym.mod & (KMOD_CTRL | KMOD_GUI | KMOD_ALT))) continue;
                    auto key = ev.key.keysym.sym;
                    if (embedded && key >= SDLK_0 && key <= SDLK_6) {
                        static const char* views[] = {"hero", "top", "bottom", "front", "right", "back", "left"};
                        handleAction(views[key - SDLK_0]);
                        continue;
                    }
                    switch (key) {
                        case SDLK_LEFT: case SDLK_RIGHT: case SDLK_UP: case SDLK_DOWN: {
                            int x = (key == SDLK_RIGHT) - (key == SDLK_LEFT);
                            int y = (key == SDLK_DOWN) - (key == SDLK_UP);
                            if (ev.key.keysym.mod & KMOD_SHIFT) pan(30*x, 30*y);
                            else {
                                cam.yawDeg += x * 10;
                                cam.pitchDeg = std::clamp(cam.pitchDeg - y * 10, -89.5f, 89.5f);
                                s["shot"] = "custom";
                            }
                            renderer.resetAccumulation();
                            break;
                        }
                        case SDLK_EQUALS: case SDLK_PLUS: case SDLK_MINUS:
                            cam.distanceM = std::clamp(cam.distanceM * (key == SDLK_MINUS ? 1.2f : 1/1.2f), 0.005f, 8.0f);
                            renderer.resetAccumulation();
                            break;
                        case SDLK_o: handleAction("ortho"); break;
                        case SDLK_HOME:
                        case SDLK_f: handleAction("fit"); break;
                        case SDLK_r:
                            if (embedded) std::cout << "refresh" << std::endl;
                            else handleAction("cw");
                            break;
                        case SDLK_ESCAPE:
                            if (embedded && !ev.key.repeat) std::cout << "escape" << std::endl;
                            break;
                        case SDLK_b: handleAction("flip"); break;
                        case SDLK_h: handleAction("hud"); break;
                        case SDLK_i: handleAction("inspector"); break;
                        case SDLK_t: handleAction("turntable"); break;
                        case SDLK_1: handleAction("hero"); break;
                        case SDLK_2: handleAction("closeup"); break;
                        case SDLK_3: handleAction("top"); break;
                        case SDLK_4: handleAction("bottom"); break;
                        case SDLK_5: handleAction("edge"); break;
                        default: break;
                    }
                } else if (!ImGui::GetIO().WantCaptureMouse) {
                    if (ev.type == SDL_MOUSEBUTTONDOWN) {
                        if (embedded) std::cout << "dismiss" << std::endl;
                        const auto mods = SDL_GetModState();
                        if (ev.button.button == SDL_BUTTON_LEFT && ev.button.clicks == 2) {
                            handleAction("fit");
                            continue;
                        }
                        if (ev.button.button == SDL_BUTTON_LEFT)
                            drag = drags[mods & KMOD_ALT ? 5 : mods & KMOD_SHIFT ? 3 : mods & (KMOD_CTRL|KMOD_GUI) ? 4 : 0];
                        else if (ev.button.button == SDL_BUTTON_MIDDLE) drag = drags[1];
                        else if (ev.button.button == SDL_BUTTON_RIGHT) drag = drags[2];
                        lastMx = ev.button.x; lastMy = ev.button.y;
                    } else if (ev.type == SDL_MOUSEMOTION && (drag != "none")) {
                        int dx = ev.motion.x - lastMx;
                        int dy = ev.motion.y - lastMy;
                        lastMx = ev.motion.x; lastMy = ev.motion.y;
                        if (drag == "rotate") {
                            s["turntable"] = false;
                            s["shot"] = "custom";
                            cam.yawDeg -= dx * 0.35f;
                            cam.pitchDeg = std::clamp(cam.pitchDeg + dy * 0.30f, -89.5f, 89.5f);
                        } else if (drag == "roll") {
                            cam.rollDeg += dx * .35f;
                            s["shot"] = "custom";
                        } else if (drag == "zoom") {
                            cam.distanceM = std::clamp(cam.distanceM * std::exp(.01f * direction * dy), .005f, 8.f);
                        } else if (drag == "pan") {
                            pan(dx, dy);
                        }
                        renderer.resetAccumulation();
                    } else if (ev.type == SDL_MOUSEWHEEL) {
                        const auto mods = SDL_GetModState();
                        const auto& wheel = wheels[mods & KMOD_SHIFT ? 1 : mods & (KMOD_CTRL|KMOD_GUI) ? 2 : mods & KMOD_ALT ? 3 : 0];
                        if (wheel != "zoom") {
                            if (wheel == "none") continue;
                            float x = ev.wheel.preciseX, y = ev.wheel.preciseY;
                            pan(35 * (wheel == "pan-h" ? y : wheel == "pan-v" ? 0 : x), wheel == "pan-h" ? 0 : 35*y);
                            renderer.resetAccumulation();
                            continue;
                        }
                        float before = cam.distanceM;
                        cam.distanceM = std::clamp(cam.distanceM * std::pow(0.88f, direction * ev.wheel.preciseY),
                                                   0.005f, 8.0f);
                        int x, y;
                        SDL_GetMouseState(&x, &y);
                        const auto view = viewport();
                        float shift = 1 - before / cam.distanceM;
                        pan((x - view.cx) * shift, (y - view.cy) * shift);
                        renderer.resetAccumulation();
                    }
                }
            }

            if (s.value("turntable", false)) {
                cam.yawDeg += dt * 18.0f;
                if (cam.yawDeg > 180.0f) cam.yawDeg -= 360.0f;
                renderer.resetAccumulation();
            }

            WGPUSurfaceTexture surfTex{};
            wgpuSurfaceGetCurrentTexture(ctx.surface, &surfTex);
            if (surfTex.status != WGPUSurfaceGetCurrentTextureStatus_SuccessOptimal &&
                surfTex.status != WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal) {
                if (surfTex.texture) wgpuTextureRelease(surfTex.texture);
                SDL_Delay(8);
                continue;
            }
            WGPUTextureView backView = wgpuTextureCreateView(surfTex.texture, nullptr);

            cam.focalLengthMm = s.value("focal", 85.0f);
            cam.fstop = s.value("aperture", 18.0f);
            cam.focusOffsetMm = s.value("focusOffset", 0.0f);
            cam.ortho = s.value("ortho", false);
            cam.dofEnabled = s.value("dof", true) && !cam.ortho;
            RenderSettings rs = settingsFromJson(s, schema, assetsDir, ctx, renderer);

            const bool rtMode = s.value("realtime", false);
            if (rtMode != prevRtMode) {
                renderer.resetAccumulation();
                prevRtMode = rtMode;
            }
            const uint32_t targetSamples = static_cast<uint32_t>(std::clamp(s.value("samples", 32), 1, 256));
            const bool activeMove = drag != "none" || s.value("turntable", false);

            // Center the interactive preview in the uncovered area. Exports
            // keep the original camera and never include the drawer offset.
            CameraState preview = cam;
            if (embedded && s.value("inspector", false)) {
                int w, h;
                SDL_GetWindowSize(window, &w, &h);
                const auto view = viewport();
                preview.distanceM *= view.scale;
                offset(preview, view.cx-w*.5f, view.cy-h*.5f);
            }
            const bool ready = (rtMode && !flagRtIndirect) || renderer.pollBvh(ctx, rs.flipBack);
            if (firstFrame || !ready || rtMode || activeMove) {
                // Realtime mode or active drag: stay in fast 60+ FPS Stage 1 Deferred (never run idle PT!)
                rs.realtime = true;
                rs.pathtrace = false;
                rs.useOidn = false;
                rs.rtIndirect = flagRtIndirect && ready && !firstFrame;
                prevWasDeferred = true;
                renderer.resetAccumulation();
                renderer.renderSample(ctx, preview, rs, backView, true);
            } else {
                if (prevWasDeferred) {
                    renderer.resetAccumulation();
                    prevWasDeferred = false;
                }
                if (renderer.sampleCount() < targetSamples) {
                    // Idle progressive Stage 2 Path Tracing + temporally-aligned AOVs up to targetSamples
                    rs.realtime = false;
                    rs.pathtrace = true;
                    rs.useOidn = true;
                    renderer.renderSample(ctx, preview, rs, backView, true);
                    // Trigger live OIDN immediately once targetSamples (e.g. 32 or 96) finishes!
                    if (renderer.sampleCount() >= targetSamples && !renderer.isDenoised()) {
                        int oidnMs = 0;
                        if (renderer.denoiseAccumulated(ctx, &oidnMs)) {
                            renderer.presentAccumulated(ctx, backView);
                            ui.pushDebugMessage("Denoising finished (" + std::to_string(oidnMs) + " ms)",
                                                IM_COL32(104, 236, 200, 245), 4.5f, "oidn");
                        }
                    }
                } else {
                    // Converged (+ OIDN denoised): re-present accumulated HDR without burning GPU
                    rs.pathtrace = true;
                    renderer.presentAccumulated(ctx, backView);
                }
            }

            // Pure Dear ImGui overlay pass on top of the 3D scene
            ImGui_ImplSDL2_NewFrame();
            ImGui::NewFrame();
            if (!rs.pathtrace) {
                const float rawMs = std::clamp(dt * 1000.0f, 0.25f, 250.0f);
                smoothedMs = smoothedMs * 0.88f + rawMs * 0.12f;
                fpsUpdateAccum += dt;
                if (fpsUpdateAccum >= 0.15f) {
                    shownMs = smoothedMs;
                    shownFps = 1000.0f / std::max(0.1f, smoothedMs);
                    fpsUpdateAccum = 0.0f;
                }
            }
            std::string status;
            if (!rs.pathtrace) {
                char fpsBuf[64];
                std::snprintf(fpsBuf, sizeof fpsBuf, "%.1f FPS (%.2f ms)", shownFps, shownMs);
                status = std::string("Realtime\n") + fpsBuf + "\n" + ctx.adapterName;
            } else if (renderer.isDenoised()) {
                status = "Pathtracing " + std::to_string(renderer.sampleCount()) + " spp (OIDN)\n" + ctx.adapterName;
            } else {
                status = "Pathtracing " + std::to_string(renderer.sampleCount()) + "/" +
                         std::to_string(targetSamples) + "\n" + ctx.adapterName;
            }
            edited = false;
            if (visible) ui.inspector(s, manifest, status, handleAction);
            else ImGui::GetForegroundDrawList()->AddText(ImVec2(16, 16), IM_COL32_WHITE, manifest.boardName.c_str());
#ifdef __APPLE__
            hitCtx.minX = ui.dragGapMinX;
            hitCtx.maxX = ui.dragGapMaxX;
#endif
            ImGui::Render();

            WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(ctx.device, nullptr);
            WGPURenderPassColorAttachment ca{};
            ca.view = backView;
            ca.depthSlice = WGPU_DEPTH_SLICE_UNDEFINED;
            ca.loadOp = visible ? WGPULoadOp_Load : WGPULoadOp_Clear;
            ca.clearValue = {0.02, 0.02, 0.02, 1.0};
            ca.storeOp = WGPUStoreOp_Store;
            WGPURenderPassDescriptor rpd{};
            rpd.colorAttachmentCount = 1; rpd.colorAttachments = &ca;
            WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
            imguiWgpu.render(ctx, pass, ImGui::GetDrawData());
            wgpuRenderPassEncoderEnd(pass);
            wgpuRenderPassEncoderRelease(pass);
            WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, nullptr);
            wgpuQueueSubmit(ctx.queue, 1, &cb);
            wgpuCommandBufferRelease(cb);
            wgpuCommandEncoderRelease(enc);

            converged = !edited && ready && !(firstFrame && flagRtIndirect) && !activeMove && (rtMode || renderer.sampleCount() >= targetSamples)
                && !ImGui::IsAnyItemActive() && std::chrono::steady_clock::now() >= awake;
            wgpuSurfacePresent(ctx.surface);
            ++frames;
            if (embedded) {
                if (!rs.pathtrace || renderer.sampleCount() % 4 == 0 || renderer.sampleCount() >= targetSamples) {
                    std::string info = !rs.pathtrace ? "rt" : std::to_string(renderer.sampleCount()) +
                        (renderer.isDenoised() ? " spp · OIDN" : " spp");
                    if (lastStatus != info) std::cout << "status " << (lastStatus = info) << std::endl;
                }
                if (firstFrame) std::cout << "present" << std::endl;
                if (!tracing && rs.pathtrace) std::cout << "trace" << std::endl;
                std::string state = std::string("state ") + (cam.ortho ? "1 " : "0 ") +
                    (s.value("inspector", false) ? "1 " : "0 ") + s.value("shot", std::string("custom"));
                if (firstFrame || lastState != state) std::cout << (lastState = state) << std::endl;
            }
            firstFrame = false;
            tracing = rs.pathtrace;
            wgpuTextureViewRelease(backView);
            wgpuTextureRelease(surfTex.texture);
        }

        imguiWgpu.shutdown();
        ImGui_ImplSDL2_Shutdown();
        ImGui::DestroyContext();
        renderer.shutdown();
        ctx.shutdown();
        SDL_DestroyWindow(window);
        SDL_Quit();
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "[sexcrandr_wgpu] Fatal: " << e.what() << "\n";
        return 1;
    }
}
