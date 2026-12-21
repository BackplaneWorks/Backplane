#ifdef __APPLE__
#import <Cocoa/Cocoa.h>
#import <QuartzCore/CAMetalLayer.h>
#include <SDL2/SDL.h>
#include <SDL2/SDL_syswm.h>

namespace sexcrandr::wgpu_app {

void* createMetalLayerForSDLWindow(SDL_Window* window) {
    SDL_SysWMinfo wm{};
    SDL_VERSION(&wm.version);
    if (!SDL_GetWindowWMInfo(window, &wm)) return nullptr;
    NSWindow* nsWin = wm.info.cocoa.window;
    NSView* view = [nsWin contentView];
    [view setWantsLayer:YES];
    CAMetalLayer* layer = [CAMetalLayer layer];
    layer.contentsScale = nsWin.backingScaleFactor > 0 ? nsWin.backingScaleFactor : 2.0;
    [view setLayer:layer];
    return (__bridge void*)layer;
}

} // namespace sexcrandr::wgpu_app
#endif
