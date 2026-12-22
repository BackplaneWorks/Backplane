#pragma once

#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <nlohmann/json.hpp>
#include <array>
#include <vector>
#include <sstream>
#include <stdexcept>
#include <string>

namespace sexcrandr {

using Json = nlohmann::ordered_json;

inline Json readJson(const std::filesystem::path& path) {
    std::ifstream stream(path);
    if (!stream) throw std::runtime_error("Cannot open " + path.string());
    return Json::parse(stream);
}

struct Component {
    std::string ref, value, footprint, layer, mount;
    bool dnp;
    float x, y, rotation;
    std::array<float, 4> bounds;

    bool bottom() const { return layer.rfind("B.", 0) == 0; }
    const char* category() const { return dnp ? "virtual" : mount.c_str(); }
};

struct SceneManifest {
    std::vector<Component> components;
    int layerCount = 0;
    std::filesystem::path topLayers, botLayers;

    std::filesystem::path sceneDir;
    std::string boardName, boardFile;
    float boardSizeX_mm = 84.0f;
    float boardSizeZ_mm = 54.0f;
    float boardCenterX_mm = 42.0f;
    float boardCenterZ_mm = 27.0f;
    float boardYBot_mm = 0.0f;
    float boardYTop_mm = 1.6f;

    std::filesystem::path boardGlb;
    std::filesystem::path componentsGlb;
    std::filesystem::path solderGlb;

    std::filesystem::path topBaseColor;
    std::filesystem::path topSurface;
    std::filesystem::path topNormal;
    std::filesystem::path botBaseColor;
    std::filesystem::path botSurface;
    std::filesystem::path botNormal;
};

struct CliOptions {
    std::string sceneJsonPath;
    std::string outPngPath = "sexcrandr_out.png";
    std::string outDir;
    std::string shot = "hero";
    std::vector<std::string> shots;
    std::string studio = "dark";
    std::string hdri;
    std::string finish;
    int width = 1440;
    int height = 960;
    int samples = 0; // 0 = auto (64 in headless stochastic export, schema default interactively)
    bool ortho = false;
    bool headless = false;
    bool realtime = false;
    bool dof = true;
    bool solder = true;
    bool mat = true;
    bool hdriBg = true;
    bool cameraPolish = true;
    int focusStack = 1;
    float focusOffsetMm = 0.0f;
    bool hasFstop = false;
    float fstop = 11.0f;
    bool hasExposure = false;
    float exposure = -0.35f;
    bool hasYaw = false;
    float yawDeg = -22.0f;
    bool hasPitch = false;
    float pitchDeg = 32.0f;
};

inline SceneManifest manifestFromJson(const Json& doc, const std::filesystem::path& sceneDir) {
    SceneManifest m;
    m.sceneDir = sceneDir;
    const auto pair = [&](const char* key, float& a, float& b) {
        a = doc.at(key).at(0).get<float>();
        b = doc.at(key).at(1).get<float>();
    };
    pair("board_size_mm", m.boardSizeX_mm, m.boardSizeZ_mm);
    pair("board_center_mm", m.boardCenterX_mm, m.boardCenterZ_mm);
    pair("board_y_mm", m.boardYBot_mm, m.boardYTop_mm);
    if (doc.contains("pcb_file") && doc["pcb_file"].is_string()) {
        m.boardFile = doc["pcb_file"].get<std::string>();
        m.boardName = std::filesystem::path(m.boardFile).filename().string();
    } else {
        m.boardName = sceneDir.filename().string();
    }
    m.layerCount = doc.value("layer_count", 0);
    if (doc.contains("components"))
        for (const auto& p : doc.at("components")) {
            const auto& xy = p.at("pos_mm");
            float x = xy.at(0), y = xy.at(1);
            m.components.push_back({p.value("ref", ""), p.value("value", ""), p.value("footprint", ""),
                                    p.value("layer", "F.Cu"), p.value("mount", "virtual"),
                                    p.value("dnp", false), x, y, p.value("rot_deg", 0.f),
                                    p.value("bbox_mm", std::array<float, 4>{x - 1, y - 1, x + 1, y + 1})});
        }
    const auto& assets = doc.at("assets");
    auto rel = [&](const std::string& key, const std::string& def) {
        return m.sceneDir / assets.value(key, def);
    };
    if (assets.contains("top_layers")) m.topLayers = rel("top_layers", "");
    if (assets.contains("bot_layers")) m.botLayers = rel("bot_layers", "");
    m.boardGlb = rel("board_glb", "board.glb");
    m.componentsGlb = rel("components_glb", "components.glb");
    m.solderGlb = rel("solder_glb", "solder.glb");
    m.topBaseColor = rel("top_basecolor", "top_basecolor.png");
    m.topSurface = rel("top_surface", "top_surface.png");
    m.topNormal = rel("top_normal", "top_normal.png");
    m.botBaseColor = rel("bot_basecolor", "bot_basecolor.png");
    m.botSurface = rel("bot_surface", "bot_surface.png");
    m.botNormal = rel("bot_normal", "bot_normal.png");
    return m;
}

inline SceneManifest loadManifest(const std::string& jsonPath) {
    return manifestFromJson(readJson(jsonPath), std::filesystem::path(jsonPath).parent_path());
}

inline CliOptions parseCli(int argc, char** argv) {
    CliOptions opt;
    for (int i = 1; i < argc; ++i) {
        std::string a = argv[i];
        auto next = [&]() -> std::string {
            if (i + 1 >= argc) throw std::runtime_error("Missing value for " + a);
            return argv[++i];
        };
        if (a == "--scene")
            opt.sceneJsonPath = next();
        else if (a == "--out")
            opt.outPngPath = next();
        else if (a == "--out-dir")
            opt.outDir = next();
        else if (a == "--shot")
            opt.shot = next();
        else if (a == "--shots") {
            std::stringstream ss(next());
            std::string item;
            while (std::getline(ss, item, ',')) {
                if (!item.empty()) opt.shots.push_back(item);
            }
        } else if (a == "--studio" || a == "--bg")
            opt.studio = next();
        else if (a == "--finish")
            opt.finish = next();
        else if (a == "--hdri")
            opt.hdri = next();
        else if (a == "--samples")
            opt.samples = std::stoi(next());
        else if (a == "--ortho")
            opt.ortho = true;
        else if (a == "--realtime")
            opt.realtime = true;
        else if (a == "--width")
            opt.width = std::stoi(next());
        else if (a == "--height")
            opt.height = std::stoi(next());
        else if (a == "--headless")
            opt.headless = true;
        else if (a == "--no-dof")
            opt.dof = false;
        else if (a == "--no-solder")
            opt.solder = false;
        else if (a == "--no-mat")
            opt.mat = false;
        else if (a == "--mat")
            opt.mat = true;
        else if (a == "--no-hdri-bg")
            opt.hdriBg = false;
        else if (a == "--hdri-bg")
            opt.hdriBg = true;
        else if (a == "--no-polish")
            opt.cameraPolish = false;
        else if (a == "--focus-stack")
            opt.focusStack = std::max(1, std::stoi(next()));
        else if (a == "--focus-offset")
            opt.focusOffsetMm = std::stof(next());
        else if (a == "--fstop") {
            opt.fstop = std::stof(next());
            opt.hasFstop = true;
        } else if (a == "--exposure") {
            opt.exposure = std::stof(next());
            opt.hasExposure = true;
        } else if (a == "--yaw") {
            opt.yawDeg = std::stof(next());
            opt.hasYaw = true;
        } else if (a == "--pitch") {
            opt.pitchDeg = std::stof(next());
            opt.hasPitch = true;
        }
    }
    if (opt.width <= 0 || opt.height <= 0) throw std::runtime_error("Invalid image dimensions");
    return opt;
}

} // namespace sexcrandr
