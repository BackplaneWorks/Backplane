#include "MacWindowStyle.h"

#if defined(__APPLE__)
#import <Cocoa/Cocoa.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <SDL.h>
#include <SDL_syswm.h>
#include <algorithm>
#include <cmath>

namespace sexcrandr {

bool macCopyPng(const void* bytes, std::size_t size) {
    @autoreleasepool {
        NSData* data = [NSData dataWithBytes:bytes length:size];
        NSPasteboard* board = [NSPasteboard generalPasteboard];
        [board clearContents];
        return [board setData:data forType:NSPasteboardTypePNG];
    }
}

MacWindowChrome configureStyledWindow(SDL_Window* window) {
    MacWindowChrome chrome{};
    if (!window) return chrome;
    SDL_SysWMinfo wmi;
    SDL_VERSION(&wmi.version);
    if (!SDL_GetWindowWMInfo(window, &wmi) || wmi.subsystem != SDL_SYSWM_COCOA) {
        return chrome;
    }
    NSWindow* nsWin = wmi.info.cocoa.window;
    if (!nsWin) return chrome;

    @autoreleasepool {
        nsWin.styleMask |= NSWindowStyleMaskFullSizeContentView;
        nsWin.titlebarAppearsTransparent = YES;
        nsWin.titleVisibility = NSWindowTitleHidden;
        nsWin.movableByWindowBackground = NO;
        if (@available(macOS 10.14, *)) {
            nsWin.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
        }
        nsWin.backgroundColor = [NSColor colorWithSRGBRed:(11.0 / 255.0)
                                                    green:(13.0 / 255.0)
                                                     blue:(17.0 / 255.0)
                                                    alpha:1.0];
        // Attach a clean empty compact unified toolbar so macOS natively positions the traffic
        // lights at comfortable ~19 pt vertical center (matching modern macOS / Backplane chrome).
        if (!nsWin.toolbar) {
            NSToolbar* tb = [[NSToolbar alloc] initWithIdentifier:@"SexyRendrUnifiedChrome"];
            tb.showsBaselineSeparator = NO;
            nsWin.toolbar = tb;
        }
        if (@available(macOS 11.0, *)) {
            nsWin.toolbarStyle = NSWindowToolbarStyleUnifiedCompact;
        }
        [nsWin layoutIfNeeded];

        const float winH = static_cast<float>(nsWin.frame.size.height);
        float centerY = 19.0f;
        float leftInset = 82.0f;
        NSButton* closeBtn = [nsWin standardWindowButton:NSWindowCloseButton];
        NSButton* zoomBtn = [nsWin standardWindowButton:NSWindowZoomButton];
        if (closeBtn) {
            const NSRect r = [closeBtn convertRect:closeBtn.bounds toView:nil];
            if (r.size.height > 0.0 && winH > 0.0f) {
                const float measured = winH - static_cast<float>(NSMidY(r));
                if (measured >= 10.0f && measured <= 32.0f) centerY = measured;
            }
        }
        if (zoomBtn) {
            const NSRect r = [zoomBtn convertRect:zoomBtn.bounds toView:nil];
            if (r.size.width > 0.0) {
                const float measured = std::ceil(static_cast<float>(NSMaxX(r)) + 14.0f);
                if (measured >= 64.0f && measured <= 120.0f) leftInset = measured;
            }
        }
        chrome.centerY = centerY;
        chrome.stripHeight = std::max(36.0f, std::round(centerY * 2.0f));
        chrome.leftInset = leftInset;
    }
    return chrome;
}

std::string macSavePngDialog(SDL_Window* window, const std::string& defaultFilename,
                             const std::string& title) {
    (void)window;
    std::string chosen;
    @autoreleasepool {
        NSSavePanel* panel = [NSSavePanel savePanel];
        panel.title = [NSString stringWithUTF8String:title.c_str()];
        panel.prompt = @"Export";
        panel.canCreateDirectories = YES;
        panel.extensionHidden = NO;
        if (!defaultFilename.empty()) {
            panel.nameFieldStringValue = [NSString stringWithUTF8String:defaultFilename.c_str()];
        } else {
            panel.nameFieldStringValue = @"studio_render.png";
        }
        if (@available(macOS 11.0, *)) {
            panel.allowedContentTypes = @[UTTypePNG];
        } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
            panel.allowedFileTypes = @[@"png"];
#pragma clang diagnostic pop
        }
        if ([panel runModal] == NSModalResponseOK && panel.URL && panel.URL.path) {
            const char* utf8 = [panel.URL.path UTF8String];
            if (utf8) chosen = utf8;
        }
    }
    return chosen;
}

} // namespace sexcrandr
#endif
