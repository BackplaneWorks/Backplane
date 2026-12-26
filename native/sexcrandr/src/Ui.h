#pragma once
// The whole sexcrandr interface, written once in Dear ImGui and driven by
// ui_schema.json. It has no renderer or window-system dependency: the native
// viewer draws it through Filament (ImGuiLayer), the web viewer through a
// WebAssembly build of this same file (web/ui_web.cpp).
#include "SceneConfig.h"

#include <cstdint>
#include <functional>
#include <string>
#include <vector>

struct ImFont;

namespace sexcrandr {

class Ui {
  public:
    static bool bottomDrawer(float width) { return width < 540; }
    static float drawerSize(float width, float height) {
        return bottomDrawer(width) ? height * 0.46f : 260.0f;
    }
    // Needs a current ImGui context. Applies the schema's theme.
    void setup(Json uiSchema);
    // Rebuilds the font atlas from TTF data (either may be empty). density is
    // the framebuffer scale, so text stays sharp on HiDPI screens. The caller
    // uploads the atlas texture.
    void addFonts(std::vector<uint8_t> uiTtf, std::vector<uint8_t> monoTtf, float density = 1);

    // Draws menu bar and inspector. Widgets write values straight into
    // `settings` and then call `edited(key)`; buttons, toggles and menu items
    // call `action(key)` and leave the change to the host.
    void inspector(Json& settings, const SceneManifest& scene, const std::string& status,
                   const std::function<void(const std::string&)>& action);

    struct DebugMessage {
        std::string text;
        uint32_t color = 0;     // ABGR ImU32 (0 = default Unreal teal)
        double expiresAt = 0.0; // steady clock expiry
        std::string key;        // optional key to replace an existing message in place
    };
    void pushDebugMessage(const std::string& text, uint32_t color = 0, float durationSec = 4.5f,
                          const std::string& key = {});
    // Whether a timed message is fading out or due to go, so the next frame differs.
    bool fading() const;

    const Component* selected = nullptr;
    const Component* hovered = nullptr;
    std::string notice, distance;
    float trafficLightInset = 0.0f;  // Left margin reserved for native macOS traffic lights (0 on other platforms)
    float topStripHeight = 38.0f;    // Darker top strip containing traffic lights & floating toolbar pills
    float topStripCenterY = 19.0f;   // Exact vertical center (pt) matching traffic lights & pill buttons
    float dragGapMinX = 0.0f;        // Open draggable gap between top-left and top-right pills
    float dragGapMaxX = 0.0f;
    int openTab = -1;
    std::function<void(const std::string&)> edited;

    // Screen rectangles of the widgets drawn last frame, for UI tests.
    struct Item {
        std::string name;
        float x0, y0, x1, y1;
    };
    bool recordItems = false;
    std::vector<Item> items;

  protected:
    Json schema;

  private:
    void mark(const std::string& name);
    void markAt(const std::string& name, float x, float y, float w, float h);
    char search[128]{};
    ImFont* mMonoFont = nullptr; // Roboto Mono for read-outs; null = default font
    std::vector<uint8_t> mUiTtf, mMonoTtf;
    std::vector<DebugMessage> mDebugMessages;
};

} // namespace sexcrandr
