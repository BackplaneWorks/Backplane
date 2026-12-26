#include "Ui.h"

#include <imgui.h>

#include <algorithm>
#include <chrono>
#include <cctype>
#include <cmath>
#include <cstdio>

namespace sexcrandr {

namespace {

// A blocking GPU export can take seconds within a single ImGui frame.
double noticeTime() {
    return std::chrono::duration<double>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

constexpr double kFadeSec = 0.8;

enum class Icon {
    None,
    Menu,
    Cube,
    Ortho,
    Lit,
    Eye,
    Bolt,
    Dof,
    Bloom,
    Ruler,
    Grid,
    Camera,
    Copy,
    Sliders,
};

constexpr float kPi = 3.14159265358979323846f;

void drawIcon(ImDrawList* dl, Icon icon, ImVec2 c, float r, ImU32 col) {
    switch (icon) {
        case Icon::None:
            return;
        case Icon::Menu:
            for (float dy : {-r * 0.58f, 0.0f, r * 0.58f})
                dl->AddLine({c.x - r * 0.78f, c.y + dy}, {c.x + r * 0.78f, c.y + dy}, col, 1.55f);
            return;
        case Icon::Cube: {
            ImVec2 pts[6];
            for (int i = 0; i < 6; ++i) {
                const float a = -kPi * 0.5f + i * (kPi / 3.0f);
                pts[i] = {c.x + std::cos(a) * r * 0.92f, c.y + std::sin(a) * r * 0.92f};
            }
            dl->AddPolyline(pts, 6, col, ImDrawFlags_Closed, 1.35f);
            dl->AddLine(c, pts[1], col, 1.2f);
            dl->AddLine(c, pts[3], col, 1.2f);
            dl->AddLine(c, pts[5], col, 1.2f);
            return;
        }
        case Icon::Ortho: {
            const float d = r * 0.78f;
            dl->AddRect({c.x - d, c.y - d}, {c.x + d, c.y + d}, col, 1.5f, 0, 1.35f);
            const ImU32 dim = (col & 0x00FFFFFFu) | (((col >> 24) * 140 / 255) << 24);
            dl->AddLine({c.x - d, c.y}, {c.x + d, c.y}, dim, 1.0f);
            dl->AddLine({c.x, c.y - d}, {c.x, c.y + d}, dim, 1.0f);
            return;
        }
        case Icon::Lit: {
            const float rad = r * 0.82f;
            dl->AddCircle(c, rad, col, 20, 1.35f);
            // Left shaded hemisphere
            dl->PathArcTo(c, rad - 0.5f, kPi * 0.5f, kPi * 1.5f, 12);
            const ImU32 fill = (col & 0x00FFFFFFu) | (((col >> 24) * 200 / 255) << 24);
            dl->PathFillConvex(fill);
            dl->AddCircleFilled({c.x + rad * 0.34f, c.y - rad * 0.30f}, rad * 0.22f, col, 10);
            return;
        }
        case Icon::Eye: {
            const float rx = r * 0.95f, ry = r * 0.55f;
            dl->AddBezierCubic({c.x - rx, c.y}, {c.x - rx * 0.45f, c.y - ry * 1.35f},
                               {c.x + rx * 0.45f, c.y - ry * 1.35f}, {c.x + rx, c.y}, col, 1.35f);
            dl->AddBezierCubic({c.x - rx, c.y}, {c.x - rx * 0.45f, c.y + ry * 1.35f},
                               {c.x + rx * 0.45f, c.y + ry * 1.35f}, {c.x + rx, c.y}, col, 1.35f);
            dl->AddCircleFilled(c, r * 0.30f, col, 12);
            return;
        }
        case Icon::Bolt: {
            const ImVec2 p[] = {
                {c.x + r * 0.16f, c.y - r * 0.92f}, {c.x - r * 0.62f, c.y + r * 0.10f},
                {c.x + r * 0.02f, c.y + r * 0.10f}, {c.x - r * 0.18f, c.y + r * 0.92f},
                {c.x + r * 0.62f, c.y - r * 0.12f}, {c.x - r * 0.02f, c.y - r * 0.12f},
            };
            dl->AddTriangleFilled(p[0], p[1], p[2], col);
            dl->AddTriangleFilled(p[0], p[2], p[5], col);
            dl->AddTriangleFilled(p[5], p[2], p[4], col);
            dl->AddTriangleFilled(p[2], p[3], p[4], col);
            return;
        }
        case Icon::Dof: {
            const float rad = r * 0.84f;
            dl->AddCircle(c, rad, col, 20, 1.35f);
            for (int i = 0; i < 6; ++i) {
                const float a0 = i * (kPi / 3.0f);
                const float a1 = a0 + 1.15f;
                dl->AddLine({c.x + std::cos(a0) * rad, c.y + std::sin(a0) * rad},
                            {c.x + std::cos(a1) * rad * 0.42f, c.y + std::sin(a1) * rad * 0.42f}, col, 1.1f);
            }
            return;
        }
        case Icon::Bloom: {
            dl->AddCircleFilled(c, r * 0.34f, col, 12);
            for (int i = 0; i < 8; ++i) {
                const float a = i * (kPi * 0.25f);
                dl->AddLine({c.x + std::cos(a) * r * 0.56f, c.y + std::sin(a) * r * 0.56f},
                            {c.x + std::cos(a) * r * 0.92f, c.y + std::sin(a) * r * 0.92f}, col, 1.3f);
            }
            return;
        }
        case Icon::Ruler: {
            const float d = r * 0.78f;
            const ImVec2 a{c.x - d, c.y + d * 0.45f}, b{c.x + d * 0.45f, c.y - d};
            const ImVec2 off{r * 0.38f, r * 0.38f};
            const ImVec2 q[4] = {a, b, {b.x + off.x, b.y + off.y}, {a.x + off.x, a.y + off.y}};
            dl->AddPolyline(q, 4, col, ImDrawFlags_Closed, 1.3f);
            for (float t : {0.28f, 0.52f, 0.76f}) {
                const ImVec2 p{a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t};
                dl->AddLine(p, {p.x + off.x * 0.55f, p.y + off.y * 0.55f}, col, 1.15f);
            }
            return;
        }
        case Icon::Grid: {
            const float d = r * 0.78f;
            dl->AddRect({c.x - d, c.y - d}, {c.x + d, c.y + d}, col, 1.8f, 0, 1.25f);
            for (float s : {-d * 0.34f, d * 0.34f}) {
                dl->AddLine({c.x - d, c.y + s}, {c.x + d, c.y + s}, col, 1.1f);
                dl->AddLine({c.x + s, c.y - d}, {c.x + s, c.y + d}, col, 1.1f);
            }
            return;
        }
        case Icon::Copy:
            dl->AddRect({c.x - 2, c.y - 2}, {c.x + 6, c.y + 6}, col, 1, 0, 1.4f);
            dl->AddLine({c.x - 6, c.y + 2}, {c.x - 6, c.y - 6}, col, 1.4f);
            dl->AddLine({c.x - 6, c.y - 6}, {c.x + 2, c.y - 6}, col, 1.4f);
            break;
        case Icon::Camera: {
            const float w = r * 0.88f, h = r * 0.62f;
            dl->AddRect({c.x - w, c.y - h * 0.75f}, {c.x + w, c.y + h * 1.05f}, col, 2.0f, 0, 1.3f);
            dl->AddLine({c.x - w * 0.38f, c.y - h * 0.75f}, {c.x - w * 0.22f, c.y - h * 1.18f}, col, 1.25f);
            dl->AddLine({c.x - w * 0.22f, c.y - h * 1.18f}, {c.x + w * 0.22f, c.y - h * 1.18f}, col, 1.25f);
            dl->AddLine({c.x + w * 0.22f, c.y - h * 1.18f}, {c.x + w * 0.38f, c.y - h * 0.75f}, col, 1.25f);
            dl->AddCircle({c.x, c.y + h * 0.16f}, r * 0.34f, col, 14, 1.3f);
            return;
        }
        case Icon::Sliders: {
            const float d = r * 0.80f;
            const float ys[3] = {-r * 0.56f, 0.0f, r * 0.56f};
            const float kx[3] = {-r * 0.28f, r * 0.34f, -r * 0.08f};
            for (int i = 0; i < 3; ++i) {
                dl->AddLine({c.x - d, c.y + ys[i]}, {c.x + d, c.y + ys[i]}, col, 1.25f);
                dl->AddCircleFilled({c.x + kx[i], c.y + ys[i]}, r * 0.23f, col, 10);
            }
            return;
        }
    }
}

void drawChevron(ImDrawList* dl, ImVec2 c, ImU32 col) {
    dl->AddLine({c.x - 3.0f, c.y - 1.3f}, {c.x, c.y + 1.8f}, col, 1.35f);
    dl->AddLine({c.x, c.y + 1.8f}, {c.x + 3.0f, c.y - 1.3f}, col, 1.35f);
}

constexpr float kPillH = 26.0f;
constexpr float kPillR = 0.0f;

struct PillResult {
    bool pressed = false;
    ImVec2 min{};
    ImVec2 max{};
};

PillResult pillButton(const char* id, Icon icon, const char* label, bool chevron, bool active, bool open,
                      bool goldText = false, const char* tooltip = nullptr) {
    const float iconW = icon != Icon::None ? 14.0f : 0.0f;
    const ImVec2 txtSz = (label && *label) ? ImGui::CalcTextSize(label) : ImVec2{0, 0};
    const float chevW = chevron ? 9.0f : 0.0f;
    const bool iconOnly = (icon != Icon::None) && (!label || !*label) && !chevron;
    float w = iconOnly ? kPillH : 20.0f + iconW + txtSz.x + chevW;
    if (!iconOnly && icon != Icon::None && txtSz.x > 0) w += 6.0f;
    if (!iconOnly && chevron && (txtSz.x > 0 || icon != Icon::None)) w += 5.0f;
    w = std::ceil(w);

    const float dpi = std::max(1.0f, ImGui::GetIO().DisplayFramebufferScale.x);
    const auto snap = [&](float v) { return std::round(v * dpi) / dpi; };
    const ImVec2 raw0 = ImGui::GetCursorScreenPos();
    const ImVec2 p0{snap(raw0.x), snap(raw0.y)};
    const bool pressed = ImGui::InvisibleButton(id, {w, kPillH});
    const ImVec2 p1{p0.x + w, p0.y + kPillH};
    const bool hovered = ImGui::IsItemHovered();
    const bool held = ImGui::IsItemActive();

    ImDrawList* dl = ImGui::GetWindowDrawList();
    dl->_FringeScale = 1.0f / dpi;
    ImU32 bg = IM_COL32(28, 31, 38, 228);
    ImU32 border = IM_COL32(255, 255, 255, 52);
    ImU32 fg = goldText ? IM_COL32(236, 198, 86, 255) : IM_COL32(224, 230, 240, 255);
    if (active) {
        bg = held      ? IM_COL32(64, 140, 248, 245)
             : hovered ? IM_COL32(46, 124, 238, 240)
                       : IM_COL32(31, 108, 224, 235);
        border = IM_COL32(255, 255, 255, 72);
        fg = IM_COL32(255, 255, 255, 255);
    } else if (held) {
        bg = IM_COL32(58, 64, 76, 240);
        border = IM_COL32(255, 255, 255, 82);
        fg = goldText ? IM_COL32(250, 218, 114, 255) : IM_COL32(255, 255, 255, 255);
    } else if (open || hovered) {
        bg = IM_COL32(42, 47, 56, 235);
        border = IM_COL32(255, 255, 255, 68);
        fg = goldText ? IM_COL32(246, 210, 102, 255) : IM_COL32(244, 247, 252, 255);
    }
    dl->AddRectFilled(p0, p1, bg, kPillR);
    dl->AddRect(p0, p1, border, kPillR, 0, 1.0f);

    const float cy = (p0.y + p1.y) * 0.5f;
    if (iconOnly) {
        drawIcon(dl, icon, {(p0.x + p1.x) * 0.5f, cy}, 6.6f, fg);
    } else {
        float x = p0.x + 10.0f;
        if (icon != Icon::None) {
            drawIcon(dl, icon, {x + iconW * 0.5f, cy}, 6.4f, fg);
            x += iconW + (txtSz.x > 0 ? 6.0f : 0.0f);
        }
        if (txtSz.x > 0) {
            dl->AddText({snap(x), snap(cy - txtSz.y * 0.5f)}, fg, label);
        }
        if (chevron) {
            const ImU32 ccol = (fg & 0x00FFFFFFu) | 0xB0000000u;
            drawChevron(dl, {p1.x - 11.5f, cy + 0.5f}, ccol);
        }
    }
    if (tooltip && hovered) ImGui::SetTooltip("%s", tooltip);
    return {pressed, p0, p1};
}

struct SegSpec {
    const char* id;
    Icon icon;
    const char* label;
    bool active;
    bool mono;
    const char* tooltip;
};

int segmentedPill(const SegSpec* segs, int count, ImFont* monoFont) {
    float widths[6]{};
    float totalW = 0.0f;
    for (int i = 0; i < count; ++i) {
        if (segs[i].mono && monoFont) ImGui::PushFont(monoFont);
        const ImVec2 tsz = (segs[i].label && *segs[i].label) ? ImGui::CalcTextSize(segs[i].label) : ImVec2{0, 0};
        if (segs[i].mono && monoFont) ImGui::PopFont();
        const float iw = segs[i].icon != Icon::None ? 14.0f : 0.0f;
        float w = 18.0f + iw + tsz.x + ((iw > 0 && tsz.x > 0) ? 5.0f : 0.0f);
        if (iw > 0 && tsz.x == 0) w = 28.0f;
        w = std::ceil(w);
        widths[i] = w;
        totalW += w;
    }

    const float dpi = std::max(1.0f, ImGui::GetIO().DisplayFramebufferScale.x);
    const auto snap = [&](float v) { return std::round(v * dpi) / dpi; };
    const ImVec2 raw0 = ImGui::GetCursorScreenPos();
    const ImVec2 origin{snap(raw0.x), snap(raw0.y)};
    ImDrawList* dl = ImGui::GetWindowDrawList();
    dl->_FringeScale = 1.0f / dpi;
    dl->AddRectFilled(origin, {origin.x + totalW, origin.y + kPillH}, IM_COL32(28, 31, 38, 228), kPillR);

    int clicked = -1;
    float x = origin.x;
    for (int i = 0; i < count; ++i) {
        ImGui::SetCursorScreenPos({x, origin.y});
        const float w = widths[i];
        const bool pressed = ImGui::InvisibleButton(segs[i].id, {w, kPillH});
        const bool hovered = ImGui::IsItemHovered();
        const bool held = ImGui::IsItemActive();
        if (pressed) clicked = i;

        const ImVec2 p0{x, origin.y}, p1{x + w, origin.y + kPillH};
        ImDrawFlags corners = ImDrawFlags_RoundCornersNone;
        if (count == 1)
            corners = ImDrawFlags_RoundCornersAll;
        else if (i == 0)
            corners = ImDrawFlags_RoundCornersLeft;
        else if (i == count - 1)
            corners = ImDrawFlags_RoundCornersRight;

        ImU32 fg = IM_COL32(224, 230, 240, 255);
        if (segs[i].active) {
            const ImU32 fill = held      ? IM_COL32(64, 140, 248, 245)
                               : hovered ? IM_COL32(46, 124, 238, 240)
                                         : IM_COL32(31, 108, 224, 235);
            dl->AddRectFilled(p0, p1, fill, kPillR, corners);
            fg = IM_COL32(255, 255, 255, 255);
        } else if (held) {
            dl->AddRectFilled(p0, p1, IM_COL32(58, 64, 76, 240), kPillR, corners);
            fg = IM_COL32(255, 255, 255, 255);
        } else if (hovered) {
            dl->AddRectFilled(p0, p1, IM_COL32(42, 47, 56, 235), kPillR, corners);
            fg = IM_COL32(244, 247, 252, 255);
        }

        if (i > 0)
            dl->AddLine({x, origin.y + 1.0f}, {x, origin.y + kPillH - 1.0f},
                        IM_COL32(255, 255, 255, 48), 1.0f);

        const float cy = origin.y + kPillH * 0.5f;
        if (segs[i].mono && monoFont) ImGui::PushFont(monoFont);
        const ImVec2 tsz = (segs[i].label && *segs[i].label) ? ImGui::CalcTextSize(segs[i].label) : ImVec2{0, 0};
        const float iw = segs[i].icon != Icon::None ? 14.0f : 0.0f;
        const float contentW = iw + tsz.x + ((iw > 0 && tsz.x > 0) ? 5.0f : 0.0f);
        float cx = x + (w - contentW) * 0.5f;
        if (segs[i].icon != Icon::None) {
            drawIcon(dl, segs[i].icon, {cx + iw * 0.5f, cy}, 6.4f, fg);
            cx += iw + 5.0f;
        }
        if (tsz.x > 0) dl->AddText({snap(cx), snap(cy - tsz.y * 0.5f)}, fg, segs[i].label);
        if (segs[i].mono && monoFont) ImGui::PopFont();
        if (segs[i].tooltip && hovered) ImGui::SetTooltip("%s", segs[i].tooltip);
        x += w;
    }

    dl->AddRect(origin, {origin.x + totalW, origin.y + kPillH}, IM_COL32(255, 255, 255, 52), kPillR, 0, 1.0f);
    // Advance cursor cleanly for subsequent SameLine() calls
    ImGui::SetCursorScreenPos(origin);
    ImGui::Dummy({totalW, kPillH});
    return clicked;
}

} // namespace

void Ui::setup(Json uiSchema) {
    schema = std::move(uiSchema);
    ImGui::StyleColorsDark();
    ImGuiStyle& st = ImGui::GetStyle();
    const auto& sp = schema.at("spacing");
    const float pad = sp["padding"], gap = sp["gap"];
    st.WindowRounding = 0;
    st.PopupRounding = 0;
    st.FrameRounding = 0;
    st.GrabRounding = 0;
    st.TabRounding = 0;
    st.WindowPadding = {pad, pad};
    st.FramePadding = {sp["frameX"], sp["frameY"]};
    st.ItemSpacing = {gap, gap};
    st.WindowBorderSize = 1;
    st.PopupBorderSize = 1;
    st.FrameBorderSize = 1;
    st.AntiAliasedLines = true;
    st.AntiAliasedLinesUseTex = false;
    st.AntiAliasedFill = true;
    const auto color = [&](const char* key, std::initializer_list<ImGuiCol> slots, float alpha = 1.0f) {
        const auto hex = std::stoul(schema["theme"][key].get<std::string>().substr(1), nullptr, 16);
        for (auto slot : slots)
            st.Colors[slot] = ImVec4((hex >> 16) / 255.f, ((hex >> 8) & 255) / 255.f, (hex & 255) / 255.f, alpha);
    };
    color("text", {ImGuiCol_Text});
    color("muted", {ImGuiCol_TextDisabled});
    color("window", {ImGuiCol_WindowBg, ImGuiCol_PopupBg, ImGuiCol_ScrollbarBg}, 0.94f);
    st.Colors[ImGuiCol_Border] = {1.0f, 1.0f, 1.0f, 0.18f};
    st.Colors[ImGuiCol_Separator] = {1.0f, 1.0f, 1.0f, 0.14f};
    color("title", {ImGuiCol_TitleBg, ImGuiCol_TitleBgActive, ImGuiCol_TitleBgCollapsed, ImGuiCol_MenuBarBg}, 0.96f);
    st.Colors[ImGuiCol_FrameBg] = {0.11f, 0.12f, 0.15f, 0.92f};
    st.Colors[ImGuiCol_FrameBgHovered] = {0.16f, 0.18f, 0.22f, 0.95f};
    st.Colors[ImGuiCol_FrameBgActive] = {0.22f, 0.25f, 0.30f, 0.98f};
    st.Colors[ImGuiCol_Button] = {0.11f, 0.12f, 0.15f, 0.92f};
    st.Colors[ImGuiCol_ButtonHovered] = {0.16f, 0.18f, 0.22f, 0.95f};
    st.Colors[ImGuiCol_ButtonActive] = {0.23f, 0.25f, 0.30f, 0.98f};
    st.Colors[ImGuiCol_Header] = {0.14f, 0.16f, 0.20f, 0.90f};
    st.Colors[ImGuiCol_HeaderHovered] = {0.19f, 0.21f, 0.26f, 0.95f};
    st.Colors[ImGuiCol_HeaderActive] = {0.25f, 0.28f, 0.34f, 0.98f};
    st.Colors[ImGuiCol_Tab] = {0.11f, 0.12f, 0.15f, 0.92f};
    st.Colors[ImGuiCol_TabDimmed] = {0.09f, 0.10f, 0.13f, 0.90f};
    st.Colors[ImGuiCol_TabHovered] = {0.17f, 0.19f, 0.24f, 0.95f};
    st.Colors[ImGuiCol_ScrollbarGrab] = {0.24f, 0.27f, 0.33f, 0.90f};
    // Crisp Unreal Engine blue accent for active states/selections
    const ImVec4 ueBlue{0.15f, 0.47f, 0.94f, 1.0f};
    st.Colors[ImGuiCol_TabSelected] = ueBlue;
    st.Colors[ImGuiCol_TabDimmedSelected] = {0.12f, 0.36f, 0.72f, 1.0f};
    st.Colors[ImGuiCol_SliderGrab] = ueBlue;
    st.Colors[ImGuiCol_SliderGrabActive] = {0.26f, 0.58f, 1.0f, 1.0f};
    st.Colors[ImGuiCol_CheckMark] = {0.36f, 0.67f, 1.0f, 1.0f};
    st.Colors[ImGuiCol_NavCursor] = ueBlue;
}

void Ui::addFonts(std::vector<uint8_t> uiTtf, std::vector<uint8_t> monoTtf, float density) {
    if (!uiTtf.empty()) mUiTtf = std::move(uiTtf);
    if (!monoTtf.empty()) mMonoTtf = std::move(monoTtf);
    ImGuiIO& io = ImGui::GetIO();
    io.Fonts->Clear();
    mMonoFont = nullptr;
    const float px = schema.value("spacing", Json::object()).value("font", 13.0f);
    ImFontConfig cfg;
    cfg.FontDataOwnedByAtlas = false;
    cfg.RasterizerDensity = density > 0 ? density : 1.0f;
    cfg.OversampleH = 2;
    cfg.OversampleV = 2;
    cfg.PixelSnapH = true;
    if (!mUiTtf.empty()) io.Fonts->AddFontFromMemoryTTF(mUiTtf.data(), int(mUiTtf.size()), px, &cfg);
    if (io.Fonts->Fonts.empty()) io.Fonts->AddFontDefault();
    if (!mMonoTtf.empty())
        mMonoFont = io.Fonts->AddFontFromMemoryTTF(mMonoTtf.data(), int(mMonoTtf.size()), px, &cfg);
    io.Fonts->Build();
}

void Ui::mark(const std::string& name) {
    if (!recordItems) return;
    const ImVec2 a = ImGui::GetItemRectMin(), b = ImGui::GetItemRectMax();
    items.push_back({name, a.x, a.y, b.x, b.y});
}

void Ui::markAt(const std::string& name, float x, float y, float w, float h) {
    if (recordItems) items.push_back({name, x, y, x + w, y + h});
}

void Ui::inspector(Json& s, const SceneManifest& scene, const std::string& status,
                   const std::function<void(const std::string&)>& action) {
    items.clear();
    const auto flag = [&](const std::string& k) { return s.contains(k) && s[k].is_boolean() && s[k].get<bool>(); };
    const auto number = [&](const std::string& k, float fallback = 0) {
        return s.contains(k) && s[k].is_number() ? s[k].get<float>() : fallback;
    };
    const auto text = [&](const std::string& k) {
        return s.contains(k) && s[k].is_string() ? s[k].get<std::string>() : std::string();
    };
    const auto changed = [&](const std::string& k) {
        if (edited) edited(k);
    };
    const ImVec2 display = ImGui::GetIO().DisplaySize;
    constexpr ImGuiWindowFlags kBarFlags = ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoBackground |
                                           ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoMove |
                                           ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoFocusOnAppearing;

    // Reset draggable top-center gap (empty strip between left and right pills drags window natively).
    dragGapMinX = trafficLightInset > 0.0f ? trafficLightInset : 0.0f;
    dragGapMaxX = display.x;

    if (!flag("hud")) return;

    const auto label = [&](std::string key) {
        if (schema["labels"].contains(key)) return schema["labels"][key].get<std::string>();
        key[0] = char(std::toupper(key[0]));
        return key;
    };

    const bool embedded = flag("embedded");
    float stripH = embedded ? 0.0f : std::max(36.0f, topStripHeight);
    if (!embedded) {
    const float centerY = topStripCenterY > 0.0f ? topStripCenterY : (stripH * 0.5f);
    {
        const float dpi = std::max(1.0f, ImGui::GetIO().DisplayFramebufferScale.x);
        const auto snap = [dpi](float v) { return std::round(v * dpi) / dpi; };
        ImDrawList* bgDl = ImGui::GetBackgroundDrawList();
        bgDl->_FringeScale = 1.0f / dpi;
        bgDl->AddRectFilled({0.0f, 0.0f}, {display.x, stripH}, IM_COL32(11, 13, 17, 232));
        bgDl->AddLine({0.0f, snap(stripH - 0.5f)}, {display.x, snap(stripH - 0.5f)}, IM_COL32(255, 255, 255, 28), 1.0f);
    }

    const float leftBarX = trafficLightInset > 0.0f ? trafficLightInset : 10.0f;
    // Align pill vertical center (WindowPadding.y = 2 + kPillH * 0.5) to exact centerY of traffic lights!
    const float topBarY = std::round(centerY - kPillH * 0.5f - 2.0f);

    // Keep each segmented group (including Save + Copy) intact on narrow windows.
    const auto nextPill = [&](float needed) {
        if (ImGui::GetItemRectMax().x + 6 + needed <= display.x - 12) ImGui::SameLine();
        else ImGui::Dummy({0, 4});
    };
    // ---- 1. Unreal-Style Floating Top-Left Pill Bar ----
    ImGui::SetNextWindowPos({leftBarX, topBarY}, ImGuiCond_Always);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, {2, 2});
    ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing, {6, 0});
    if (ImGui::Begin("##ue_top_left", nullptr, kBarFlags)) {
        const auto popSection = [](const char* title) {
            ImGui::PushStyleColor(ImGuiCol_Text, IM_COL32(138, 152, 174, 255));
            ImGui::TextUnformatted(title);
            ImGui::PopStyleColor();
        };
        const auto openBelow = [](const char* popId, const PillResult& r) {
            if (r.pressed) ImGui::OpenPopup(popId);
        };

        // 1a. Hamburger Menu Pill
        const auto rMenu = pillButton("##pill_menu", Icon::Menu, nullptr, false, false,
                                      ImGui::IsPopupOpen("##pop_menu"), false, "Viewport Menu");
        mark("menu:File");
        openBelow("##pop_menu", rMenu);

        nextPill(54 + ImGui::CalcTextSize("Orthographic").x);
        // 1b. Perspective / Orthographic + Preset Angles Pill
        const bool isOrtho = flag("ortho");
        const auto rProj = pillButton("##pill_proj", isOrtho ? Icon::Ortho : Icon::Cube,
                                      isOrtho ? "Orthographic" : "Perspective", true, false,
                                      ImGui::IsPopupOpen("##pop_proj"), false, "Projection & Camera Angles");
        mark("menu:View");
        openBelow("##pop_proj", rProj);

        nextPill(54 + ImGui::CalcTextSize("Copper").x);
        // 1c. Lit / View Mode + Studio HDRIs Pill
        const char* litLabel = flag("copper") ? "Copper" : int(number("body")) == 1 ? "X-Ray" : "Lit";
        const auto rLit = pillButton("##pill_lit", Icon::Lit, litLabel, true, false,
                                     ImGui::IsPopupOpen("##pop_lit"), false, "View Mode, Studio HDRIs & Backdrop");
        mark("menu:Lighting");
        openBelow("##pop_lit", rLit);

        nextPill(54 + ImGui::CalcTextSize("Show").x);
        // 1d. Show / Layer Visibility Pill
        const auto rShow = pillButton("##pill_show", Icon::Eye, "Show", true, false,
                                      ImGui::IsPopupOpen("##pop_show"), false, "Layer & Overlay Visibility");
        mark("menu:Layers");
        openBelow("##pop_show", rShow);

        nextPill(34 + ImGui::CalcTextSize("Quality: Realtime").x);
        // 1e. Quality / Scalability Pill (Unreal gold accent)
        const bool isRt = flag("realtime");
        const int spp = int(number("samples", 32));
        const char* qualLabel = isRt ? "Quality: Realtime" : (spp > 32 ? "Quality: Ultra" : "Quality: Studio");
        const auto rQual = pillButton("##pill_qual", Icon::None, qualLabel, true, false,
                                      ImGui::IsPopupOpen("##pop_qual"), true, "Accumulation & Export Quality");
        mark("menu:Quality");
        openBelow("##pop_qual", rQual);

        stripH = std::max(stripH, rQual.max.y + 5);
        // ---- Popups for Left Pills (anchored cleanly 6px below each pill) ----
        ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, {10, 8});
        ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing, {8, 5});

        ImGui::SetNextWindowPos({rMenu.min.x, rMenu.max.y + 6.0f}, ImGuiCond_Always);
        if (ImGui::BeginPopup("##pop_menu")) {
            popSection("SCENE");
            if (ImGui::MenuItem("Save Studio PNG...")) action("export");
            mark("menuitem:export");
            if (ImGui::MenuItem("Copy Studio PNG")) action("copy");
            mark("menuitem:copy");
            if (ImGui::MenuItem("Reload PCB from Disk")) action("reload");
            mark("menuitem:reload");
            ImGui::Separator();
            popSection("VIEWPORT");
            if (ImGui::MenuItem("Inspector Panel", "I", flag("inspector"))) action("inspector");
            if (ImGui::MenuItem("Hide HUD", "H")) action("hud");
            mark("menuitem:hud");
            if (ImGui::MenuItem("Fit to Board", "F")) action("fit");
            if (ImGui::MenuItem("Flip Board (Top/Bot)", "B", flag("flip"))) action("flip");
            if (ImGui::MenuItem("Turntable Orbit", "T", flag("turntable"))) action("turntable");
            ImGui::EndPopup();
        }

        ImGui::SetNextWindowPos({rProj.min.x, rProj.max.y + 6.0f}, ImGuiCond_Always);
        if (ImGui::BeginPopup("##pop_proj")) {
            popSection("PROJECTION");
            if (ImGui::MenuItem("Perspective", "O", !isOrtho))
                if (isOrtho) action("ortho");
            if (ImGui::MenuItem("Orthographic", "O", isOrtho))
                if (!isOrtho) action("ortho");
            ImGui::Separator();
            popSection("STUDIO SHOTS");
            const std::string curShot = text("shot");
            for (auto [id, title, kbd] : {
                     std::tuple{"hero", "Hero 3/4", "0"},
                     std::tuple{"closeup", "Macro Close-Up", "7"},
                     std::tuple{"corner", "Corner Detail", "8"},
                     std::tuple{"edge", "Low Grazing Edge", "9"},
                 }) {
                if (ImGui::MenuItem(title, kbd, curShot == id)) action(id);
            }
            ImGui::Separator();
            popSection("STANDARD ANGLES");
            for (auto [id, title, kbd] : {
                     std::tuple{"top", "Top", "1"},
                     std::tuple{"bottom", "Bottom", "2"},
                     std::tuple{"front", "Front", "3"},
                     std::tuple{"back", "Back", "4"},
                     std::tuple{"left", "Left", "5"},
                     std::tuple{"right", "Right", "6"},
                 }) {
                if (ImGui::MenuItem(title, kbd, curShot == id)) action(id);
            }
            ImGui::Separator();
            if (ImGui::MenuItem("Rotate +90°", "R")) action("cw");
            if (ImGui::MenuItem("Fit to Board", "F")) action("fit");
            ImGui::EndPopup();
        }

        ImGui::SetNextWindowPos({rLit.min.x, rLit.max.y + 6.0f}, ImGuiCond_Always);
        if (ImGui::BeginPopup("##pop_lit")) {
            popSection("VIEW MODE");
            const bool isCopper = flag("copper");
            const int bodyMode = int(number("body", 0));
            if (ImGui::MenuItem("Studio Lit", nullptr, !isCopper && bodyMode == 0)) {
                if (isCopper) action("copper");
                if (bodyMode != 0) {
                    s["body"] = 0;
                    changed("body");
                }
            }
            if (ImGui::MenuItem("X-Ray FR4", nullptr, !isCopper && bodyMode == 1)) {
                if (isCopper) action("copper");
                s["body"] = 1;
                changed("body");
            }
            if (ImGui::MenuItem("Copper Only", nullptr, isCopper)) action("copper");
            if (schema.contains("hdris") && schema["hdris"].is_array() && !schema["hdris"].empty()) {
                ImGui::Separator();
                popSection("LIGHTING HDRI");
                const int curHdri = int(number("hdri", 0));
                for (int i = 0; i < int(schema["hdris"].size()); ++i) {
                    const std::string hname = schema["hdris"][i][0].get<std::string>();
                    if (ImGui::MenuItem(hname.c_str(), nullptr, curHdri == i)) {
                        s["hdri"] = i;
                        changed("hdri");
                    }
                }
            }
            ImGui::Separator();
            popSection("BACKDROP");
            const int curBg = int(number("bg", 0));
            const char* bgs[] = {"Dark Obsidian", "Light Product", "KiCad Gradient", "Transparent"};
            for (int i = 0; i < 4; ++i) {
                if (ImGui::MenuItem(bgs[i], nullptr, curBg == i)) {
                    s["bg"] = i;
                    changed("bg");
                }
            }
            if (int(number("hdri", 0)) > 0) {
                bool showHdriBg = s.value("hdriBg", true);
                if (ImGui::MenuItem("Show HDRI Backdrop", nullptr, showHdriBg)) {
                    s["hdriBg"] = !showHdriBg;
                    changed("hdriBg");
                }
            }
            {
                bool chrome = s.value("chromePreview", false);
                if (ImGui::MenuItem("Chrome Reflection Preview", nullptr, chrome)) {
                    s["chromePreview"] = !chrome;
                    changed("chromePreview");
                }
            }
            ImGui::EndPopup();
        }

        ImGui::SetNextWindowPos({rShow.min.x, rShow.max.y + 6.0f}, ImGuiCond_Always);
        if (ImGui::BeginPopup("##pop_show")) {
            const auto toggleItem = [&](const char* key, const char* title, const char* kbd = nullptr) {
                if (ImGui::MenuItem(title, kbd, flag(key), true)) action(key);
            };
            popSection("ASSEMBLY");
            toggleItem("components", "Components (All)");
            toggleItem("smd", "SMD Parts");
            toggleItem("tht", "Through-Hole Parts");
            toggleItem("virtual", "Virtual / DNP");
            toggleItem("solder", "Reflowed Solder Fillets");
            ImGui::Separator();
            popSection("BOARD LAYERS");
            toggleItem("mask", "Soldermask");
            toggleItem("silk", "Silkscreen");
            ImGui::Separator();
            popSection("STUDIO & GUIDES");
            toggleItem("mat", "Black Cutting Mat");
            toggleItem("floor", "Studio Tabletop / Shadow");
            toggleItem("grid", "Grid Overlay", "G");
            toggleItem("axis", "XYZ Axis Gizmo");
            ImGui::EndPopup();
        }

        ImGui::SetNextWindowPos({rQual.min.x, rQual.max.y + 6.0f}, ImGuiCond_Always);
        if (ImGui::BeginPopup("##pop_qual")) {
            popSection("VIEWPORT QUALITY");
            if (ImGui::MenuItem("Realtime (Instant 1 spp)", nullptr, isRt)) {
                if (!isRt) action("realtime");
            }
            if (ImGui::MenuItem("Studio Progressive (32 spp)", nullptr, !isRt && spp <= 32)) {
                if (isRt) action("realtime");
                s["samples"] = 32;
                changed("samples");
            }
            if (ImGui::MenuItem("Ultra Progressive (96 spp)", nullptr, !isRt && spp > 32)) {
                if (isRt) action("realtime");
                s["samples"] = 96;
                changed("samples");
            }
            ImGui::Separator();
            popSection("TONE MAPPING");
            const int curTone = int(number("tone", 0));
            const char* tones[] = {"AgX Medium High Contrast", "ACES Filmic", "Khronos Neutral"};
            for (int i = 0; i < 3; ++i) {
                if (ImGui::MenuItem(tones[i], nullptr, curTone == i)) {
                    s["tone"] = i;
                    changed("tone");
                }
            }
            ImGui::Separator();
            if (ImGui::MenuItem("Save Studio PNG...")) action("export");
            if (ImGui::MenuItem("Copy Studio PNG")) action("copy");
            ImGui::EndPopup();
        }

        ImGui::PopStyleVar(2);
        dragGapMinX = ImGui::GetWindowPos().x + ImGui::GetWindowSize().x + 8.0f;
    }
    ImGui::End();
    ImGui::PopStyleVar(2);

    // ---- 2. Unreal-Style Floating Top-Right Toggle Pill Bar ----
    const bool stacked = display.x - dragGapMinX < 500 + ImGui::CalcTextSize("RealtimeInspector").x;
    if (stacked) ImGui::SetNextWindowPos({10, stripH}, ImGuiCond_Always);
    else ImGui::SetNextWindowPos({display.x - 10.0f, topBarY}, ImGuiCond_Always, {1.0f, 0.0f});
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, {2, 2});
    ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing, {6, 0});
    if (ImGui::Begin("##ue_top_right", nullptr, kBarFlags)) {
        // 2a. Realtime Toggle Pill
        if (pillButton("##pill_rt", Icon::Bolt, "Realtime", false, flag("realtime"), false, false,
                       "Toggle Instant Realtime Preview vs. Studio Progressive")
                .pressed)
            action("realtime");
        mark("toggle:realtime");

        nextPill(130);
        // 2b. [DoF | f/18] Segmented Pill
        char fstopBuf[16];
        if (flag("clickFocus"))
            std::snprintf(fstopBuf, sizeof fstopBuf, "Pick");
        else
            std::snprintf(fstopBuf, sizeof fstopBuf, "f/%.0f", number("aperture", 18.0f));
        const SegSpec dofSegs[2] = {
            {"##seg_dof", Icon::Dof, "DoF", flag("dof"), false, "Toggle Physical Optical Depth of Field"},
            {"##seg_focus", Icon::None, fstopBuf, flag("clickFocus"), true,
             "Click-to-Focus Mode (click any part on the PCB)"},
        };
        const int dofHit = segmentedPill(dofSegs, 2, mMonoFont);
        if (dofHit == 0) action("dof");
        if (dofHit == 1) {
            if (!flag("dof")) action("dof");
            action("clickFocus");
        }

        nextPill(112);
        // 2c. [Bloom | Measure | Save | Copy] Segmented Icon Pill
        const SegSpec fxSegs[4] = {
            {"##seg_bloom", Icon::Bloom, nullptr, flag("bloom"), false, "Toggle Physical Fog Glow Bloom"},
            {"##seg_measure", Icon::Ruler, nullptr, flag("measure"), false, "3D Point-to-Point Distance Ruler (M)"},
            {"##seg_export", Icon::Camera, nullptr, false, false, "Save Studio PNG"},
            {"##seg_copy", Icon::Copy, nullptr, false, false, "Copy Studio PNG to Clipboard"},
        };
        const int fxHit = segmentedPill(fxSegs, 4, mMonoFont);
        if (fxHit == 0) action("bloom");
        if (fxHit == 1) action("measure");
        if (fxHit == 2) action("export");
        if (fxHit == 3) action("copy");

        nextPill(90);
        // 2d. [Grid | 1mm] Unreal Snap-Grid Segmented Pill
        const int curStep = int(number("step", 0));
        const SegSpec gridSegs[2] = {
            {"##seg_grid", Icon::Grid, nullptr, flag("grid"), false, "Toggle Grid Overlay (G)"},
            {"##seg_step", Icon::None, curStep ? "5mm" : "1mm", false, true, "Cycle Grid Spacing (1 mm / 5 mm)"},
        };
        const int gridHit = segmentedPill(gridSegs, 2, mMonoFont);
        if (gridHit == 0) action("grid");
        if (gridHit == 1) {
            s["step"] = curStep ? 0 : 1;
            changed("step");
        }

        nextPill(40 + ImGui::CalcTextSize("Inspector").x);
        // 2e. Inspector Drawer Toggle Pill
        if (pillButton("##pill_insp", Icon::Sliders, "Inspector", false, flag("inspector"), false, false,
                       "Toggle Full Inspector Panel (I)")
                .pressed)
            action("inspector");
        mark("toggle:inspector");
        if (stacked) stripH = ImGui::GetItemRectMax().y + 5;
        else dragGapMaxX = ImGui::GetWindowPos().x - 8.0f;
    }
    ImGui::End();
    ImGui::PopStyleVar(2);

    // ---- 3. Unreal-Style Top-Left On-Screen Viewport Debug Text Stack ----
    {
        const double nowSec = noticeTime();
        mDebugMessages.erase(
            std::remove_if(mDebugMessages.begin(), mDebugMessages.end(),
                           [nowSec](const DebugMessage& m) { return m.expiresAt > 0.0 && nowSec >= m.expiresAt; }),
            mDebugMessages.end());

        ImDrawList* dl = ImGui::GetBackgroundDrawList();
        const float dpi = std::max(1.0f, ImGui::GetIO().DisplayFramebufferScale.x);
        const auto snap = [&](float v) { return std::round(v * dpi) / dpi; };
        ImFont* font = ImGui::GetFont();
        const float fontSize = font ? font->FontSize : 14.0f;
        const float lineH = std::round(fontSize * 1.32f);
        const float x0 = snap(18.0f);
        float y = snap(stripH + 14.0f);

        auto drawShadowedLine = [&](const std::string& line, ImU32 col, float alphaScale = 1.0f) {
            if (line.empty()) return;
            const uint32_t aCol = static_cast<uint32_t>(std::clamp(
                static_cast<float>((col >> 24) & 0xFFu) * alphaScale, 0.0f, 255.0f));
            const uint32_t aSh1 = static_cast<uint32_t>(std::clamp(235.0f * alphaScale, 0.0f, 255.0f));
            const uint32_t aSh2 = static_cast<uint32_t>(std::clamp(130.0f * alphaScale, 0.0f, 255.0f));
            const ImU32 finalCol = (col & 0x00FFFFFFu) | (aCol << 24);
            const ImVec2 pos{x0, snap(y)};
            dl->AddText(font, fontSize, {pos.x + 1.0f, pos.y + 1.0f}, IM_COL32(0, 0, 0, aSh1), line.c_str());
            dl->AddText(font, fontSize, {pos.x, pos.y + 1.0f}, IM_COL32(0, 0, 0, aSh2), line.c_str());
            dl->AddText(font, fontSize, pos, finalCol, line.c_str());
            y += lineH;
        };

        const ImU32 kYellow = IM_COL32(246, 214, 92, 245);
        const ImU32 kGreen  = IM_COL32(114, 236, 134, 245);
        const ImU32 kTeal   = IM_COL32(94, 224, 212, 238);
        const ImU32 kMuted  = IM_COL32(150, 216, 210, 210);

        // Multi-line status header (e.g. "Pathtracing 16/32\nApple M5 Pro" or "Realtime\n119.8 FPS (8.35 ms)\nApple M5 Pro")
        if (!status.empty()) {
            size_t start = 0;
            int lineIdx = 0;
            while (start <= status.size()) {
                size_t nl = status.find('\n', start);
                std::string seg = (nl == std::string::npos) ? status.substr(start) : status.substr(start, nl - start);
                if (!seg.empty()) {
                    const bool isActivePt = (lineIdx == 0 && seg.find('/') != std::string::npos);
                    const bool isFpsLine = (seg.find(" FPS (") != std::string::npos);
                    ImU32 lineCol = kTeal;
                    if (isActivePt)
                        lineCol = kYellow;
                    else if (isFpsLine)
                        lineCol = kGreen;
                    drawShadowedLine(seg, lineCol);
                    lineIdx++;
                }
                if (nl == std::string::npos) break;
                start = nl + 1;
            }
        }

        // Board dimensions line
        char dimBuf[96];
        if (scene.layerCount)
            std::snprintf(dimBuf, sizeof dimBuf, "%.1f x %.1f mm (%dL)", scene.boardSizeX_mm, scene.boardSizeZ_mm,
                          scene.layerCount);
        else
            std::snprintf(dimBuf, sizeof dimBuf, "%.1f x %.1f mm", scene.boardSizeX_mm, scene.boardSizeZ_mm);
        drawShadowedLine(dimBuf, kMuted);

        // Timed Unreal-style viewport debug messages (fade cleanly over last 0.8s)
        for (const auto& msg : mDebugMessages) {
            float fade = 1.0f;
            if (msg.expiresAt > 0.0) {
                const double rem = msg.expiresAt - nowSec;
                if (rem < kFadeSec) fade = static_cast<float>(std::clamp(rem / kFadeSec, 0.0, 1.0));
            }
            const ImU32 col = msg.color ? msg.color : kYellow;
            drawShadowedLine(msg.text, col, fade);
        }
    }

    }

    // ---- 4. Docked Right-Hand Inspector Sidebar (shown when Inspector pill / I is active) ----
    if (!flag("inspector") && openTab < 0) return;

    const bool bottom = embedded && bottomDrawer(display.x);
    const float extent = drawerSize(display.x, display.y);
    const float panelW = embedded ? (bottom ? display.x : extent) : std::clamp(schema.value("width", 292.0f), 250.0f, std::max(250.0f, display.x - 40.0f));
    const float panelH = bottom ? extent : std::max(120.0f, display.y - stripH);
    ImGui::SetNextWindowPos({display.x - panelW, display.y - panelH}, ImGuiCond_Always);
    ImGui::SetNextWindowSize({panelW, panelH}, ImGuiCond_Always);
    ImGui::PushStyleColor(ImGuiCol_WindowBg, IM_COL32(16, 19, 25, 238));
    ImGui::PushStyleColor(ImGuiCol_Border, IM_COL32(0, 0, 0, 0));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 0.0f);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0.0f);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, {12.0f, 10.0f});
    constexpr ImGuiWindowFlags kDockFlags =
        ImGuiWindowFlags_NoTitleBar | ImGuiWindowFlags_NoResize | ImGuiWindowFlags_NoMove |
        ImGuiWindowFlags_NoCollapse | ImGuiWindowFlags_NoSavedSettings;
    const bool dockOpen = ImGui::Begin("##docked_inspector", nullptr, kDockFlags);
    if (!dockOpen) {
        ImGui::End();
        ImGui::PopStyleVar(3);
        ImGui::PopStyleColor(2);
        return;
    }
    ImDrawList* wdl = ImGui::GetWindowDrawList();
    wdl->_FringeScale = 1.0f / std::max(1.0f, ImGui::GetIO().DisplayFramebufferScale.x);
    // Crisp 1px left vertical divider separating the docked sidebar from the 3D viewport
    wdl->AddLine({display.x - panelW + 0.5f, stripH}, {display.x - panelW + 0.5f, display.y},
                 IM_COL32(255, 255, 255, 24), 1.0f);

    // Compact docked header bar ("INSPECTOR" + right-aligned close button)
    {
        ImGui::AlignTextToFramePadding();
        ImGui::PushStyleColor(ImGuiCol_Text, IM_COL32(160, 172, 194, 255));
        ImGui::TextUnformatted(embedded ? label("studio").c_str() : "INSPECTOR");
        ImGui::PopStyleColor();
        const float closeSize = ImGui::GetFrameHeight();
        ImGui::SameLine(ImGui::GetContentRegionAvail().x + ImGui::GetCursorPosX() - closeSize);
        ImGui::PushStyleColor(ImGuiCol_Button, IM_COL32(0, 0, 0, 0));
        ImGui::PushStyleColor(ImGuiCol_ButtonHovered, IM_COL32(255, 255, 255, 22));
        ImGui::PushStyleColor(ImGuiCol_ButtonActive, IM_COL32(255, 255, 255, 38));
        if (ImGui::Button("x##close_inspector", {closeSize, closeSize})) {
            openTab = -1;
            if (flag("inspector")) action("inspector");
        }
        ImGui::PopStyleColor(3);
        ImGui::Separator();
        ImGui::Spacing();
    }
    if (embedded) {
        const auto choice = [&](const char* name, bool selected) {
            return ImGui::RadioButton(label(name).c_str(), selected) && !selected;
        };
        if (choice("realtime", flag("realtime"))) action("realtime");
        const auto nextChoice = [&](const char* key) {
            const float needed = ImGui::GetFrameHeight() + ImGui::CalcTextSize(label(key).c_str()).x + 18;
            if (ImGui::GetItemRectMax().x + needed < ImGui::GetWindowPos().x + ImGui::GetWindowWidth() - 12)
                ImGui::SameLine();
        };
        nextChoice("trace");
        if (choice("trace", !flag("realtime"))) action("realtime");
        if (choice("dark", number("bg") == 0)) { s["bg"] = 0; changed("bg"); }
        nextChoice("light");
        if (choice("light", number("bg") == 1)) { s["bg"] = 1; changed("bg"); }
        for (const auto* name : {"mat", "dof"}) {
            bool enabled = flag(name);
            if (ImGui::Checkbox(label(name).c_str(), &enabled)) action(name);
        }
        ImGui::Separator();
    }
    const float frame = ImGui::GetFrameHeight();
    const auto slider = [&](const std::string& k, const std::string& title, float lo, float hi, float step,
                            const std::string& fmt) {
        float v = number(k, lo);
        const bool moved = ImGui::SliderFloat(title.c_str(), &v, lo, hi, fmt.c_str(), ImGuiSliderFlags_AlwaysClamp);
        markAt("slider:" + k, ImGui::GetItemRectMin().x, ImGui::GetItemRectMin().y, ImGui::CalcItemWidth(), frame);
        if (moved) {
            s[k] = std::clamp(std::round(v / step) * step, lo, hi);
            changed(k);
        }
    };
    ImGui::PushItemWidth(ImGui::GetContentRegionAvail().x * .57f);
    if (embedded) {
        ImGui::PushItemWidth(-1);
        ImGui::TextUnformatted(label("exposure").c_str());
        slider("exposure", "##exposure", -4, 4, .1f, "%.1f EV");
        ImGui::TextUnformatted(label("aperture").c_str());
        slider("aperture", "##aperture", 1.4f, 32, .1f, "f/%.1f");
        ImGui::PopItemWidth();
    } else if (ImGui::BeginTabBar("tabs")) {
        int index = 0;
        for (const auto& tab : schema["tabs"]) {
            const bool requested = index++ == openTab;
            const std::string& tabName = tab["name"].get_ref<const std::string&>();
            const bool shown = ImGui::BeginTabItem(tabName.c_str(), nullptr,
                                                   requested ? ImGuiTabItemFlags_SetSelected : 0);
            mark("tab:" + tabName);
            if (!shown) continue;
            if (requested) openTab = -1;
            ImGui::TextDisabled("%s", tab["title"].get_ref<const std::string&>().c_str());
            for (const auto& section : tab["sections"]) {
                const std::string& sectionName = section[0].get_ref<const std::string&>();
                const bool open = ImGui::CollapsingHeader(sectionName.c_str(), ImGuiTreeNodeFlags_DefaultOpen);
                mark("header:" + sectionName);
                if (!open) continue;
                for (size_t j = 1; j < section.size(); ++j) {
                    const auto& c = section[j];
                    const std::string type = c[0], k = c.size() > 1 ? c[1].get<std::string>() : "";
                    ImGui::PushID(k.c_str());
                    if (type == "row" || type == "projection") {
                        int count = std::max(1, int(c.size()) - 1);
                        float w = (ImGui::GetContentRegionAvail().x -
                                   (count - 1) * ImGui::GetStyle().ItemSpacing.x) /
                                  count;
                        for (int i = 1; i <= count; ++i) {
                            if (i > 1) ImGui::SameLine();
                            const std::string id = type == "projection" ? "ortho" : c[i].get<std::string>();
                            std::string title = id == "ortho" && !flag("ortho") ? "Perspective" : label(id);
                            bool active = id == "ortho" || id == "export" || text("shot") == id || flag(id);
                            if (active)
                                ImGui::PushStyleColor(ImGuiCol_Button,
                                                      ImGui::GetStyleColorVec4(ImGuiCol_TabSelected));
                            const bool pressed = ImGui::Button(title.c_str(), {w, 0});
                            mark("button:" + id);
                            if (active) ImGui::PopStyleColor();
                            if (pressed) action(id);
                        }
                    } else if (type == "check" || type == "clip") {
                        auto key = type == "clip" ? "clip" + k : k;
                        bool v = flag(key);
                        const bool pressed = ImGui::Checkbox(label(key).c_str(), &v);
                        mark("check:" + key);
                        if (pressed) action(key);
                        if (type == "clip" && flag(key)) {
                            slider("min" + k, k + " Min", 0, number("max" + k, 100), .1f, "%.1f%%");
                            slider("max" + k, k + " Max", number("min" + k, 0), 100, .1f, "%.1f%%");
                        }
                    } else if (type == "slider") {
                        const float step = c[5];
                        std::string fmt = c.size() > 7 ? c[7].get<std::string>() : "";
                        fmt += step == 1 ? "%.0f" : step == .1f ? "%.1f" : "%.2f";
                        fmt += c[6] == "%" ? "%%" : c[6].get<std::string>();
                        slider(k, c[2], c[3], c[4], step, fmt);
                    } else if (type == "combo") {
                        std::vector<std::string> choices;
                        if (k == "finish")
                            for (auto& f : schema["finishes"]) choices.push_back(f[0]);
                        else if (k == "resolution")
                            for (auto& r : schema["resolutions"])
                                choices.push_back(r[0].dump() + " × " + r[1].dump());
                        else
                            choices = c[3].get<std::vector<std::string>>();
                        if (choices.empty()) choices.push_back("");
                        const int i = std::clamp(int(number(k)), 0, int(choices.size()) - 1);
                        const ImVec2 at = ImGui::GetCursorScreenPos();
                        markAt("combo:" + k, at.x, at.y, ImGui::CalcItemWidth(), frame);
                        if (ImGui::BeginCombo(c[2].get_ref<const std::string&>().c_str(), choices[i].c_str())) {
                            for (int n = 0; n < int(choices.size()); ++n) {
                                const bool picked = ImGui::Selectable(choices[n].c_str(), n == i);
                                mark("choice:" + std::to_string(n));
                                if (!picked) continue;
                                s[k] = n;
                                if (k == "finish") {
                                    const auto& f = schema["finishes"][n];
                                    s["tint"] = f[1];
                                    s["coat"] = f[2];
                                    s["rough"] = f[3];
                                }
                                changed(k);
                            }
                            ImGui::EndCombo();
                        }
                    } else if (type == "color") {
                        const std::string hexIn = text(k).size() == 7 ? text(k) : "#ffffff";
                        unsigned long rgb = std::stoul(hexIn.substr(1), nullptr, 16);
                        float v[] = {float(rgb >> 16) / 255, float(rgb >> 8 & 255) / 255,
                                     float(rgb & 255) / 255};
                        const bool picked = ImGui::ColorEdit3("Mask Tint", v, ImGuiColorEditFlags_NoInputs);
                        markAt("color:" + k, ImGui::GetItemRectMin().x, ImGui::GetItemRectMin().y, frame, frame);
                        if (picked) {
                            char hex[8];
                            std::snprintf(hex, sizeof hex, "#%02x%02x%02x", int(v[0] * 255), int(v[1] * 255),
                                          int(v[2] * 255));
                            s[k] = hex;
                            s["finish"] = schema["finishes"].size() - 1;
                            changed(k);
                        }
                    } else if (type == "parts") {
                        ImGui::SetNextItemWidth(-1);
                        ImGui::InputTextWithHint("##search", "Search ref, value, footprint", search,
                                                 sizeof search);
                        mark("search");
                        auto lower = [](std::string str) {
                            for (char& ch : str) ch = char(std::tolower(static_cast<unsigned char>(ch)));
                            return str;
                        };
                        auto query = lower(search);
                        ImGui::PushFont(mMonoFont);
                        if (ImGui::BeginListBox("##parts", {-1, 92})) {
                            for (const auto& p : scene.components) {
                                if (!query.empty() &&
                                    lower(p.ref + " " + p.value + " " + p.footprint).find(query) ==
                                        std::string::npos)
                                    continue;
                                ImGui::PushID(&p);
                                const bool picked =
                                    ImGui::Selectable((p.ref + "  " + p.value).c_str(), selected == &p);
                                if (ImGui::IsItemVisible()) mark("part:" + p.ref);
                                if (picked) {
                                    selected = &p;
                                    changed("part");
                                }
                                ImGui::PopID();
                            }
                            ImGui::EndListBox();
                        }
                        if (auto p = hovered ? hovered : selected) {
                            ImGui::TextWrapped("%s  %s\n%s\n%s / %s%s\n%.2f, %.2f mm   %.1f°", p->ref.c_str(),
                                               p->value.c_str(), p->footprint.c_str(), p->layer.c_str(),
                                               p->mount.c_str(), p->dnp ? " / DNP" : "", p->x, p->y,
                                               p->rotation);
                            ImGui::PopFont();
                        } else {
                            ImGui::PopFont();
                            ImGui::TextDisabled("%s", scene.components.empty() ? "No component metadata"
                                                                               : "Select a footprint");
                        }
                    } else if (type == "ruler") {
                        ImGui::PushFont(mMonoFont);
                        ImGui::TextUnformatted(distance.c_str());
                        ImGui::PopFont();
                    }
                    ImGui::PopID();
                }
            }
            ImGui::Separator();
            if (!notice.empty())
                ImGui::TextWrapped("%s", notice.c_str());
            else
                ImGui::TextDisabled("LMB Orbit  RMB Pan  Wheel Zoom  I Inspector");
            ImGui::EndTabItem();
        }
        ImGui::EndTabBar();
    }
    ImGui::PopItemWidth();
    ImGui::End();
    ImGui::PopStyleVar(3);
    ImGui::PopStyleColor(2);
}

bool Ui::fading() const {
    const double nowSec = noticeTime();
    return std::any_of(mDebugMessages.begin(), mDebugMessages.end(), [nowSec](const DebugMessage& m) {
        return m.expiresAt > 0.0 && m.expiresAt - nowSec < kFadeSec;
    });
}

void Ui::pushDebugMessage(const std::string& text, uint32_t color, float durationSec,
                          const std::string& key) {
    if (text.empty()) return;
    const double nowSec = noticeTime();
    const double exp = durationSec > 0.0f ? (nowSec + static_cast<double>(durationSec)) : 0.0;
    if (!key.empty()) {
        for (auto& m : mDebugMessages) {
            if (m.key == key) {
                m.text = text;
                m.color = color;
                m.expiresAt = exp;
                return;
            }
        }
    }
    if (mDebugMessages.size() >= 8) {
        mDebugMessages.erase(mDebugMessages.begin());
    }
    mDebugMessages.push_back(DebugMessage{text, color, exp, key});
}

} // namespace sexcrandr
