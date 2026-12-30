cmake_minimum_required(VERSION 3.20)
project(sexcrandr_wgpu LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

set(SEXCRANDR_SHARED_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../sexcrandr" CACHE PATH "Shared sexcrandr dir")
set(IMGUI_ROOT "${SEXCRANDR_SHARED_DIR}/third_party/imgui" CACHE PATH "Path to Dear ImGui")
set(STB_ROOT   "${SEXCRANDR_SHARED_DIR}/third_party/stb"   CACHE PATH "Path to stb headers")
set(CGLTF_ROOT "${SEXCRANDR_SHARED_DIR}/third_party/cgltf" CACHE PATH "Path to cgltf.h")

if(APPLE)
    set(WGPU_PLATFORM "macos-arm64")
    set(OIDN_PLATFORM "macos-arm64")
elseif(WIN32)
    set(WGPU_PLATFORM "windows-x86_64-msvc")
    set(OIDN_PLATFORM "windows-x86_64")
elseif(CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64|ARM64)$")
    set(WGPU_PLATFORM "linux-aarch64")
    set(OIDN_PLATFORM "linux-aarch64")
else()
    set(WGPU_PLATFORM "linux-x86_64")
    set(OIDN_PLATFORM "linux-x86_64")
endif()

set(WGPU_ROOT "${SEXCRANDR_SHARED_DIR}/third_party/wgpu/${WGPU_PLATFORM}" CACHE PATH "Path to wgpu-native SDK")
set(OIDN_ROOT "${SEXCRANDR_SHARED_DIR}/third_party/oidn/${OIDN_PLATFORM}" CACHE PATH "Optional path to OIDN SDK")

# Locate SDL2
option(SEXCRANDR_STATIC_SDL2 "Require static SDL2::SDL2-static target" OFF)
option(SEXCRANDR_PORTABLE "Avoid baking absolute build-machine paths into release binaries" OFF)
set(SDL2_ROOT "" CACHE PATH "Optional path to SDL2 development kit")
if(SDL2_ROOT)
    list(PREPEND CMAKE_PREFIX_PATH "${SDL2_ROOT}" "${SDL2_ROOT}/cmake" "${SDL2_ROOT}/lib/cmake/SDL2")
endif()
if(APPLE AND NOT SDL2_ROOT AND EXISTS "/opt/homebrew/opt/sdl2")
    list(APPEND CMAKE_PREFIX_PATH "/opt/homebrew/opt/sdl2")
endif()

set(SDL2_LINK_TARGET "")
set(SDL2_EXTRA_INCLUDES "")
set(SDL2_EXTRA_LIBDIRS "")
find_package(SDL2 CONFIG QUIET)
if(SEXCRANDR_STATIC_SDL2)
    if(TARGET SDL2::SDL2-static)
        set(SDL2_LINK_TARGET SDL2::SDL2-static)
    else()
        message(FATAL_ERROR "SEXCRANDR_STATIC_SDL2=ON requires SDL2::SDL2-static (check SDL2_ROOT)")
    endif()
elseif(TARGET SDL2::SDL2)
    set(SDL2_LINK_TARGET SDL2::SDL2)
elseif(TARGET SDL2::SDL2-static)
    set(SDL2_LINK_TARGET SDL2::SDL2-static)
else()
    find_package(PkgConfig QUIET)
    if(PkgConfig_FOUND)
        pkg_check_modules(SDL2 REQUIRED sdl2)
        set(SDL2_EXTRA_INCLUDES ${SDL2_INCLUDE_DIRS})
        set(SDL2_EXTRA_LIBDIRS ${SDL2_LIBRARY_DIRS})
        set(SDL2_LINK_TARGET ${SDL2_LIBRARIES})
    else()
        find_package(SDL2 REQUIRED)
        set(SDL2_EXTRA_INCLUDES ${SDL2_INCLUDE_DIRS})
        set(SDL2_LINK_TARGET ${SDL2_LIBRARIES})
    endif()
endif()

find_package(nlohmann_json 3.10 QUIET)
if(NOT nlohmann_json_FOUND)
    include(FetchContent)
    FetchContent_Declare(nlohmann_json
        URL https://github.com/nlohmann/json/releases/download/v3.11.3/json.tar.xz
        URL_HASH SHA256=d6c65aca6b1ed68e7a182f4757257b107ae403032760ed6ef121c9d55e81757d)
    FetchContent_MakeAvailable(nlohmann_json)
endif()

set(ASSETS_DIR "${CMAKE_CURRENT_BINARY_DIR}/assets")
file(MAKE_DIRECTORY "${ASSETS_DIR}/fonts" "${ASSETS_DIR}/shaders" "${ASSETS_DIR}/hdris")

# Support building both inside kicad-mcp (../../src/kicad_mcp/sexcrandr) and Backplane (../sexcrandr/assets_src)
set(HDRIS_SRC_DIR "" CACHE PATH "Optional override directory containing bundled .hdr environment maps")
if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/../../src/kicad_mcp/sexcrandr/ui_schema.json")
    set(PY_SEXCRANDR_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../src/kicad_mcp/sexcrandr")
    set(UI_SCHEMA_SRC "${PY_SEXCRANDR_DIR}/ui_schema.json")
    set(MAT_LOGO_SRC  "${PY_SEXCRANDR_DIR}/assets/mat_logo.png")
    set(FONTS_SRC_DIR "${PY_SEXCRANDR_DIR}/web_viewer/fonts")
    if(NOT HDRIS_SRC_DIR)
        set(HDRIS_SRC_DIR "${PY_SEXCRANDR_DIR}/web_viewer/hdris")
    endif()
else()
    set(ASSETS_SRC_DIR "${SEXCRANDR_SHARED_DIR}/assets_src")
    set(UI_SCHEMA_SRC "${ASSETS_SRC_DIR}/ui_schema.json")
    set(MAT_LOGO_SRC  "${ASSETS_SRC_DIR}/mat_logo.png")
    set(FONTS_SRC_DIR "${ASSETS_SRC_DIR}/fonts")
    if(NOT HDRIS_SRC_DIR)
        set(HDRIS_SRC_DIR "${ASSETS_SRC_DIR}/hdris")
    endif()
endif()

configure_file("${UI_SCHEMA_SRC}" "${ASSETS_DIR}/ui_schema.json" COPYONLY)
configure_file("${MAT_LOGO_SRC}"  "${ASSETS_DIR}/mat_logo.png"   COPYONLY)
foreach(font Roboto.ttf RobotoMono.ttf)
    configure_file("${FONTS_SRC_DIR}/${font}" "${ASSETS_DIR}/fonts/${font}" COPYONLY)
endforeach()
file(GLOB BUNDLED_HDRIS "${HDRIS_SRC_DIR}/*.hdr")
foreach(HDR_SRC ${BUNDLED_HDRIS})
    get_filename_component(HDR_FILE "${HDR_SRC}" NAME)
    configure_file("${HDR_SRC}" "${ASSETS_DIR}/hdris/${HDR_FILE}" COPYONLY)
endforeach()
file(GLOB WGSL_SHADERS "${CMAKE_CURRENT_SOURCE_DIR}/shaders/*.wgsl")
foreach(SHD ${WGSL_SHADERS})
    get_filename_component(SHD_FILE "${SHD}" NAME)
    configure_file("${SHD}" "${ASSETS_DIR}/shaders/${SHD_FILE}" COPYONLY)
endforeach()

set(PLATFORM_SOURCES)
if(APPLE)
    enable_language(OBJCXX)
    list(APPEND PLATFORM_SOURCES
        "${SEXCRANDR_SHARED_DIR}/src/MacWindowStyle.mm"
        src/MetalSurface.mm
    )
endif()

add_executable(sexcrandr_wgpu
    src/main.cpp
    src/WgpuContext.cpp
    src/GltfLoader.cpp
    src/Bvh.cpp
    src/Renderer.cpp
    src/ImGuiWgpu.cpp
    src/NativeDialogs.cpp
    "${SEXCRANDR_SHARED_DIR}/src/Ui.cpp"
    ${PLATFORM_SOURCES}
    "${IMGUI_ROOT}/imgui.cpp"
    "${IMGUI_ROOT}/imgui_draw.cpp"
    "${IMGUI_ROOT}/imgui_tables.cpp"
    "${IMGUI_ROOT}/imgui_widgets.cpp"
    "${IMGUI_ROOT}/backends/imgui_impl_sdl2.cpp"
)

find_package(PNG 1.6 QUIET)
if(PNG_FOUND)
    target_link_libraries(sexcrandr_wgpu PRIVATE PNG::PNG)
    target_compile_definitions(sexcrandr_wgpu PRIVATE SEXCRANDR_HAS_PNG=1)
endif()

target_include_directories(sexcrandr_wgpu PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
    "${SEXCRANDR_SHARED_DIR}/src"
    "${WGPU_ROOT}/include"
    "${IMGUI_ROOT}"
    "${IMGUI_ROOT}/backends"
    "${STB_ROOT}"
    "${CGLTF_ROOT}"
    ${SDL2_EXTRA_INCLUDES}
)

if(SEXCRANDR_PORTABLE OR SEXCRANDR_STATIC_SDL2)
    target_compile_definitions(sexcrandr_wgpu PRIVATE
        SEXCRANDR_ASSETS_DIR="sexcrandr-assets"
        SEXCRANDR_SHADERS_DIR="sexcrandr-assets/shaders"
    )
else()
    target_compile_definitions(sexcrandr_wgpu PRIVATE
        SEXCRANDR_ASSETS_DIR="${ASSETS_DIR}"
        SEXCRANDR_SHADERS_DIR="${CMAKE_CURRENT_SOURCE_DIR}/shaders"
    )
endif()

if(EXISTS "${OIDN_ROOT}/include/OpenImageDenoise/oidn.h")
    target_include_directories(sexcrandr_wgpu PRIVATE "${OIDN_ROOT}/include")
    target_compile_definitions(sexcrandr_wgpu PRIVATE SEXCRANDR_HAS_OIDN=1)
    if(APPLE)
        target_link_libraries(sexcrandr_wgpu PRIVATE "${OIDN_ROOT}/lib/libOpenImageDenoise.dylib")
    elseif(WIN32)
        target_link_libraries(sexcrandr_wgpu PRIVATE "${OIDN_ROOT}/lib/OpenImageDenoise.lib")
    else()
        target_link_libraries(sexcrandr_wgpu PRIVATE "${OIDN_ROOT}/lib/libOpenImageDenoise.so")
        set_target_properties(sexcrandr_wgpu PROPERTIES
            BUILD_RPATH "\$ORIGIN/sexcrandr-lib;\$ORIGIN;${WGPU_ROOT}/lib;${OIDN_ROOT}/lib"
        )
    endif()
else()
    if(NOT APPLE AND NOT WIN32)
        set_target_properties(sexcrandr_wgpu PROPERTIES
            BUILD_RPATH "\$ORIGIN/sexcrandr-lib;\$ORIGIN;${WGPU_ROOT}/lib"
        )
    endif()
endif()

if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    # OIDN loads companion libraries with no runpath of their own. Use a
    # transitive RPATH and keep build-machine SDK paths out of the bundle.
    target_link_options(sexcrandr_wgpu PRIVATE "LINKER:--disable-new-dtags")
    set_target_properties(sexcrandr_wgpu PROPERTIES INSTALL_RPATH "$ORIGIN/sexcrandr-lib")
endif()

if(TARGET nlohmann_json::nlohmann_json)
    target_link_libraries(sexcrandr_wgpu PRIVATE nlohmann_json::nlohmann_json)
endif()

if(APPLE)
    target_link_libraries(sexcrandr_wgpu PRIVATE
        "${WGPU_ROOT}/lib/libwgpu_native.dylib"
        ${SDL2_LINK_TARGET}
        "-framework Cocoa"
        "-framework Metal"
        "-framework QuartzCore"
        "-framework IOKit"
        "-framework CoreVideo"
        "-framework UniformTypeIdentifiers"
    )
    set_target_properties(sexcrandr_wgpu PROPERTIES
        INSTALL_RPATH "@loader_path/sexcrandr-lib"
        BUILD_RPATH "@loader_path/sexcrandr-lib;@loader_path;${WGPU_ROOT}/lib;${OIDN_ROOT}/lib"
    )
elseif(WIN32)
    target_compile_definitions(sexcrandr_wgpu PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN SDL_MAIN_HANDLED)
    target_link_libraries(sexcrandr_wgpu PRIVATE
        "${WGPU_ROOT}/lib/wgpu_native.dll.lib"
        ${SDL2_LINK_TARGET}
        user32 gdi32 comdlg32 ws2_32 bcrypt userenv ntdll
    )
else()
    target_link_libraries(sexcrandr_wgpu PRIVATE
        "${WGPU_ROOT}/lib/libwgpu_native.so"
        ${SDL2_LINK_TARGET}
        X11 pthread dl m
    )
endif()
