// kicadhost: KiCad's canvas shown inside Backplane's own window on macOS.
//
// Loaded into the embedded KiCad (DYLD_INSERT_LIBRARIES, set by the runtime's launcher). A window of another process cannot be a child of
// ours, and two windows kept over each other by messages come apart: they lag in a resize, and every click on ours raises it over the
// other. So KiCad's picture is not its window here. Each frame KiCad's canvas presents goes into a layer tree of its own (CAContext), which
// Backplane shows in its window (CALayerHost, as Chromium and WebKit show their GPU processes). KiCad's real window stays where the canvas
// is on screen (menus, tooltips, the pointer's position and warps go on being right) but is transparent, takes no mouse and is never
// ordered against ours. Mouse and keyboard come from Backplane over a socket and are given to the canvas as AppKit events.
//
// BACKPLANE_KICAD_HOSTED in the environment: started for this from the beginning. An editor's frame is then transparent before it is first put
// on screen, Backplane joined or not, and stays so when Backplane goes away without a word (a crash, a restart: the next one finds it as it
// was). Only `release` makes it a window to be seen. Without it, frames are taken over when Backplane first places them and are plain
// windows again 0.4 s after the link ends.
//
// Socket: <user temp>/bp-kicadhost-<pid>.sock, one host at a time, lines of text.
//   out:  canvas <win> <context> <w> <h>            the biggest canvas of a frame; sizes in points
//         cursor <hot x> <hot y> <w> <h> <png hex>  what KiCad set
//         status <text>                             reserved, not sent: wxWidgets' status bar on macOS is wxStatusBarGeneric, which keeps its fields
//                                                   in C++ and paints them itself, so no NSTextField of it ever has the coordinates
//   in:   rect <win> <x> <y> <w> <h>                where the pane is, points from the primary display's top left
//         ev <win> <x> <y> <CGEvent hex>            a mouse event at x, y of the canvas (points, from its top left)
//         in|out <win> <x> <y>                      the pointer came or went
//         key <win> <CGEvent hex>                   a key
//         focus <win> 0|1                           who has the keyboard
//         pin <win> <x> <y>                         for the click that follows, KiCad finds the pointer there and not where it is
//         release <win>                             a plain window again, now; 0: all of them, and every one still to come
#define GL_SILENCE_DEPRECATION
#import <Cocoa/Cocoa.h>
#import <CoreImage/CoreImage.h>
#import <IOSurface/IOSurface.h>
#import <ImageIO/ImageIO.h>
#import <OpenGL/CGLIOSurface.h>
#import <OpenGL/OpenGL.h>
#import <OpenGL/gl3.h>
#import <QuartzCore/QuartzCore.h>
#include <map>
#include <mutex>
#include <objc/message.h>
#include <objc/runtime.h>
#include <set>
#include <string>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>
#include <vector>

@interface CAContext : NSObject
+ (instancetype)contextWithCGSConnection:(uint32_t)connection options:(NSDictionary*)options;
@property(readonly) uint32_t contextId;
@property(strong) CALayer* layer;
@end
extern "C" uint32_t CGSMainConnectionID(void);

namespace {
bool s_all = false, s_debug = false;   // BPHOST_ALL: titled windows too (the test host, with a plain pcbnew)
FILE* s_log = nullptr;                 // BACKPLANE_KICAD_DEBUG: beside the socket (the hub keeps KiCad's stderr to itself)
int s_client = -1;
std::mutex s_lock;
NSInteger s_keys = 0;                  // the frame that has Backplane's keyboard
int s_moving = 0;                      // a frame of ours is being placed by us
bool s_hosted_env = false;             // BACKPLANE_KICAD_HOSTED: frames are transparent from birth
bool s_free = false;                   // `release 0`: until Backplane places a frame again, all are plain windows
std::set<NSInteger> s_released;        // the frames let go of by name
bool s_inside = false;                 // the pointer is KiCad's: over the canvas and nothing of Backplane's, or it went down there and is held
NSPoint s_pin {}; double s_pinned = 0; // `pin`: where, on screen, and until when
bool s_cursor_new = false;             // a Backplane that has not been told the cursor

struct Canvas {
    CAContext* context = nil;
    CALayer* root = nil;               // no size: the picture hangs down and right from its origin, so a resize never shifts it
    CALayer* picture = nil;
    IOSurfaceRef pool[3] = {};
    GLuint tex[3] = {};
    int w = 0, h = 0, next = 0;
    CGLContextObj gl = nullptr;
    std::string said;
};
std::map<void*, Canvas> s_canvas;      // by the canvas's NSView
struct Edges { double l = 0, b = 0, r = 0, t = 0; };   // what KiCad's own panels take round the canvas
struct Place {
    NSRect pane; int tries = 0; double since = 0; bool queued = false;
    Edges edges; bool late = false; NSSize then {};   // as last measured; late: KiCad has yet to lay out the size we gave it, the canvas still `then`
};
std::map<NSInteger, Place> s_place;    // by window number
std::vector<NSInteger> s_let;          // frames of a Backplane that ended, not yet shown again (showLet)

double now() { return CACurrentMediaTime(); }
#define SAY(...) do { if (s_log) { fprintf(s_log, "kicadhost: " __VA_ARGS__); fputc('\n', s_log); fflush(s_log); } } while (0)

void out(const std::string& line) {
    std::lock_guard<std::mutex> g(s_lock);
    if (s_client < 0) return;
    std::string l = line + "\n";
    for (size_t at = 0; at < l.size();) {
        ssize_t n = write(s_client, l.data() + at, l.size() - at);
        if (n <= 0) return;
        at += (size_t)n;
    }
}

IMP swap(Class c, SEL s, IMP to) {
    Method m = class_getInstanceMethod(c, s);
    if (!m) return nullptr;
    IMP was = method_getImplementation(m);
    if (!class_addMethod(c, s, to, method_getTypeEncoding(m))) method_setImplementation(m, to);
    return was;
}

/// Frames are kept off the person's eyes whether Backplane is joined or not.
bool unseenBirth() { return s_hosted_env && !s_free; }
/// A frame Backplane shows: borderless, as the fork makes an embedded one, and big enough to be an editor. Never a dialog (titled), a menu or a
/// popup (another level). It may not have a number yet: a window made to be drawn later gets one when it is first ordered in.
bool hosted(NSWindow* w) {
    if (!w) return false;
    NSInteger n = w.windowNumber;
    if (n > 0 && s_place.count(n)) return true;
    if (n > 0 && s_released.count(n)) return false;
    if ((unseenBirth() || (s_client >= 0 && !s_free)) && !(w.styleMask & NSWindowStyleMaskTitled) && w.level == NSNormalWindowLevel && w.frame.size.width > 160 && w.frame.size.height > 100) return true;
    if (s_all && !s_free) return n > 0 && (w.styleMask & NSWindowStyleMaskTitled) && w.frame.size.width > 500;
    return false;
}
/// Not to be made key or brought to the front by KiCad itself.
bool kept(NSWindow* w) { return s_place.count(w.windowNumber) || (unseenBirth() && hosted(w)); }
NSView* biggest(NSWindow* w) {
    NSView* best = nil; double area = 0;
    for (auto& [v, c] : s_canvas) {
        NSView* n = (__bridge NSView*)v;
        if (n.window != w || n.hiddenOrHasHiddenAncestor) continue;
        double a = n.bounds.size.width * n.bounds.size.height;
        if (a > area) { area = a; best = n; }
    }
    return best;
}

// ---- the picture ---------------------------------------------------------------------------------------------------------------------

Canvas& canvas(NSView* v) {
    Canvas& c = s_canvas[(__bridge void*)v];
    if (!c.context) {
        Class k = NSClassFromString(@"CAContext");
        c.context = [[k contextWithCGSConnection:CGSMainConnectionID() options:@{}] retain];
        c.root = [[CALayer layer] retain];
        c.context.layer = c.root;
        static char gone;
        // the view's end takes its canvas with it
        struct Drop { static void run(void* view) {
            auto it = s_canvas.find(view);
            if (it == s_canvas.end()) return;
            for (auto s : it->second.pool) if (s) CFRelease(s);
            it->second.context.layer = nil; [it->second.context release]; [it->second.root release];
            s_canvas.erase(it);
        } };
        Class d = objc_getClass("BPCanvasGone");
        if (!d) {
            d = objc_allocateClassPair([NSObject class], "BPCanvasGone", 0);
            class_addIvar(d, "v", sizeof(void*), 3, "^v");
            class_addMethod(d, @selector(dealloc), imp_implementationWithBlock(^(id me) {
                void* v = nullptr; object_getInstanceVariable(me, "v", &v); Drop::run(v);
                struct objc_super up { me, [NSObject class] };
                ((void (*)(objc_super*, SEL))objc_msgSendSuper)(&up, @selector(dealloc));
            }), "v@:");
            objc_registerClassPair(d);
        }
        id o = [[d alloc] init];
        object_setInstanceVariable(o, "v", (__bridge void*)v);
        objc_setAssociatedObject(v, &gone, o, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        [o release];
    }
    return c;
}

void announce(NSView* v, Canvas& c, bool again = false) {
    if (biggest(v.window) != v) return;
    char b[160];
    snprintf(b, sizeof b, "canvas %ld %u %.1f %.1f", (long)v.window.windowNumber, c.context.contextId, v.bounds.size.width, v.bounds.size.height);
    if (!again && c.said == b) return;
    c.said = b; out(b); SAY("%s", b);
}

void show(NSView* v, Canvas& c, id contents, CALayer* layer, bool flipped) {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    if (c.picture != layer) {
        [c.picture removeFromSuperlayer];
        c.picture = layer;
        layer.opaque = YES;
        [c.root addSublayer:layer];
    }
    layer.contentsScale = v.window.backingScaleFactor;
    layer.position = CGPointZero;
    layer.anchorPoint = CGPointMake(0, flipped ? 0 : 1);
    layer.transform = flipped ? CATransform3DMakeScale(1, -1, 1) : CATransform3DIdentity;   // OpenGL's rows count from the bottom
    if (contents) {
        layer.bounds = CGRectMake(0, 0, c.w / layer.contentsScale, c.h / layer.contentsScale);
        layer.contents = contents;
    } else layer.bounds = v.bounds;
    [CATransaction commit];
    [CATransaction flush];
    announce(v, c);
}

void fit(NSWindow* w);

bool present(NSOpenGLContext* gl, NSView* v) {
    NSSize s = [v convertSizeToBacking:v.bounds.size];
    int w = (int)lround(s.width), h = (int)lround(s.height);
    if (w < 2 || h < 2) return false;
    Canvas& c = canvas(v);
    CGLContextObj cgl = gl.CGLContextObj;
    if (c.w != w || c.h != h || c.gl != cgl) {
        for (int i = 0; i < 3; i++) {
            if (c.tex[i] && c.gl == cgl) glDeleteTextures(1, &c.tex[i]);
            c.tex[i] = 0;
            if (c.pool[i]) { CFRelease(c.pool[i]); c.pool[i] = nullptr; }
        }
        c.w = w; c.h = h; c.gl = cgl;
    }
    int at = c.next;
    for (int i = 0; i < 3; i++) if (int k = (c.next + i) % 3; !c.pool[k] || !IOSurfaceIsInUse(c.pool[k])) { at = k; break; }
    c.next = (at + 1) % 3;
    GLint read = 0, draw = 0, tex = 0;
    glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING, &read); glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &draw); glGetIntegerv(GL_TEXTURE_BINDING_RECTANGLE, &tex);
    GLboolean cut = glIsEnabled(GL_SCISSOR_TEST);
    if (!c.pool[at]) {
        c.pool[at] = IOSurfaceCreate((__bridge CFDictionaryRef)@{ (id)kIOSurfaceWidth: @(w), (id)kIOSurfaceHeight: @(h), (id)kIOSurfaceBytesPerElement: @4, (id)kIOSurfacePixelFormat: @((uint32_t)'BGRA') });
        if (!c.pool[at]) return false;
        if (CGColorSpaceRef cs = v.window.colorSpace.CGColorSpace)
            if (CFPropertyListRef p = CGColorSpaceCopyPropertyList(cs)) { IOSurfaceSetValue(c.pool[at], kIOSurfaceColorSpace, p); CFRelease(p); }
        glGenTextures(1, &c.tex[at]);
        glBindTexture(GL_TEXTURE_RECTANGLE, c.tex[at]);
        CGLError e = CGLTexImageIOSurface2D(cgl, GL_TEXTURE_RECTANGLE, GL_RGBA8, w, h, GL_BGRA, GL_UNSIGNED_INT_8_8_8_8_REV, c.pool[at], 0);
        glBindTexture(GL_TEXTURE_RECTANGLE, tex);
        if (e) { SAY("texture: %s", CGLErrorString(e)); return false; }
    }
    GLuint fbo = 0;
    glGenFramebuffers(1, &fbo);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, 0);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, fbo);
    glFramebufferTexture2D(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, c.tex[at], 0);
    bool ok = glCheckFramebufferStatus(GL_DRAW_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
    if (cut) glDisable(GL_SCISSOR_TEST);
    if (ok) glBlitFramebuffer(0, 0, w, h, 0, 0, w, h, GL_COLOR_BUFFER_BIT, GL_NEAREST);
    if (cut) glEnable(GL_SCISSOR_TEST);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, read); glBindFramebuffer(GL_DRAW_FRAMEBUFFER, draw);
    glDeleteFramebuffers(1, &fbo);
    glFlush();
    if (GLenum e = glGetError(); e || !ok) { SAY("blit failed: ok %d gl %x", ok, e); return false; }
    show(v, c, (__bridge id)c.pool[at], c.picture && ![c.picture isKindOfClass:[CAMetalLayer class]] ? c.picture : [CALayer layer], true);
    return true;
}

IMP s_flush, s_drawable, s_setFrame, s_setFrameAnimate, s_setContentSize, s_alpha, s_ignores, s_isKey, s_keyWindow, s_active, s_activate, s_activate2, s_cursorSet, s_makeKey, s_locInWin, s_evWin, s_evWinNo, s_animate, s_order, s_orderFront, s_orderFrontRegardless, s_makeKeyFront, s_mouseLoc;

void flushBuffer(NSOpenGLContext* me, SEL s) {
    NSView* v = me.view;
    // the window itself is not drawn while it is hosted: no wait for a refresh nobody sees
    if (v && hosted(v.window) && present(me, v)) return;
    ((void (*)(id, SEL))s_flush)(me, s);
}

id nextDrawable(CAMetalLayer* me, SEL s) {
    auto real = (id (*)(id, SEL))s_drawable;
    static char twin;
    NSView* v = [(id)me.delegate isKindOfClass:[NSView class]] ? (NSView*)me.delegate : nil;
    if (!v || !hosted(v.window)) return real(me, s);
    CAMetalLayer* t = objc_getAssociatedObject(me, &twin);
    if (!t) { t = [CAMetalLayer layer]; objc_setAssociatedObject(me, &twin, t, OBJC_ASSOCIATION_RETAIN); }
    if (t.device != me.device) t.device = me.device;
    if (t.pixelFormat != me.pixelFormat) t.pixelFormat = me.pixelFormat;
    if (!CGSizeEqualToSize(t.drawableSize, me.drawableSize)) t.drawableSize = me.drawableSize;
    t.framebufferOnly = me.framebufferOnly; t.colorspace = me.colorspace; t.displaySyncEnabled = me.displaySyncEnabled;
    void (^put)() = ^{ show(v, canvas(v), nil, t, false); };
    if (NSThread.isMainThread) put(); else dispatch_async(dispatch_get_main_queue(), put);
    return real(t, s);
}

// ---- the window ----------------------------------------------------------------------------------------------------------------------

NSRect cocoa(NSRect top) {   // from the primary display's top left, as Backplane counts
    top.origin.y = NSScreen.screens.firstObject.frame.size.height - top.origin.y - top.size.height;
    return top;
}

/// The frame that makes the canvas fill the pane: as much bigger than the pane as KiCad's own panels take. Between our resize and KiCad's
/// layout the canvas still has its old size in the new frame: measured then, the panels would be as much too wide as the frame grew.
NSRect wanted(NSWindow* w, Place& p) {
    NSRect r = cocoa(p.pane);
    NSView* v = biggest(w);
    if (!v) return r;
    if (p.late && NSEqualSizes(v.bounds.size, p.then)) return NSMakeRect(r.origin.x - p.edges.l, r.origin.y - p.edges.b, r.size.width + p.edges.l + p.edges.r, r.size.height + p.edges.b + p.edges.t);
    NSRect c = [v convertRect:v.bounds toView:nil];
    NSSize f = w.frame.size;
    double l = c.origin.x, b = c.origin.y, rr = f.width - c.origin.x - c.size.width, t = f.height - c.origin.y - c.size.height;
    if (l < 0 || b < 0 || rr < 0 || t < 0 || l > 1600 || b > 1600 || rr > 1600 || t > 1600) return r;
    p.edges = { l, b, rr, t }; p.late = false;
    return NSMakeRect(r.origin.x - l, r.origin.y - b, r.size.width + l + rr, r.size.height + b + t);
}
void dirty(NSView* v) { [v setNeedsDisplay:YES]; for (NSView* k in v.subviews) dirty(k); }
void fitSoon(NSWindow* w);
/// Whether the picture last given to Backplane is of another size than the canvas.
bool stale(NSView* v) {
    auto it = s_canvas.find((__bridge void*)v);
    if (it == s_canvas.end() || !it->second.w) return false;
    NSSize s = [v convertSizeToBacking:v.bounds.size];
    return (int)lround(s.width) != it->second.w || (int)lround(s.height) != it->second.h;
}
void fit(NSWindow* w) {
    auto it = s_place.find(w.windowNumber);
    if (it == s_place.end()) return;
    NSSize was = w.frame.size;
    bool late = false;
    for (int i = 0; i < 2; i++) {   // the second look: KiCad may have shown or hidden a panel at the new width
        NSRect r = wanted(w, it->second);
        if (NSEqualRects(r, w.frame)) break;
        NSView* c = biggest(w);
        NSSize f = w.frame.size, old = c ? c.bounds.size : NSZeroSize;
        s_moving++;
        ((void (*)(id, SEL, NSRect, BOOL))s_setFrame)(w, @selector(setFrame:display:), r, NO);
        s_moving--;
        // not laid out yet: looked at again once it is
        if (c && !NSEqualSizes(f, w.frame.size) && NSEqualSizes(old, c.bounds.size)) { it->second.late = late = true; it->second.then = old; break; }
    }
    if (late) fitSoon(w);
    // drawn now, not when macOS next thinks the window needs it (for one that nobody sees that can be never)
    NSView* v = biggest(w);
    if (v && NSEqualSizes(was, w.frame.size) && !stale(v)) return;   // only moved
    if (v) [v setNeedsDisplay:YES]; else dirty(w.contentView);
    [w displayIfNeeded];
}
/// KiCad laid itself out (a panel came or went): placed by it once it rests. A layout that flips for ever is left alone after a while.
void fitSoon(NSWindow* w) {
    auto it = s_place.find(w.windowNumber);
    if (it == s_place.end() || it->second.queued) return;
    if (now() - it->second.since > 5) { it->second.since = now(); it->second.tries = 0; }
    if (++it->second.tries > 12) return;
    it->second.queued = true;
    NSInteger n = w.windowNumber;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        auto p = s_place.find(n);
        if (p == s_place.end()) return;
        p->second.queued = false; p->second.late = false;
        if (NSWindow* w = [NSApp windowWithWindowNumber:n]) fit(w);
    });
}

char s_shadow, s_min_size, s_content_min_size;   // on a frame made unseen: whether it had a shadow and its minimum sizes
/// Transparent, no mouse, no shadow, and free to shrink to a narrow docked pane.
void conceal(NSWindow* w) {
    if (!objc_getAssociatedObject(w, &s_shadow)) objc_setAssociatedObject(w, &s_shadow, @(w.hasShadow), OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    if (!objc_getAssociatedObject(w, &s_min_size)) {
        objc_setAssociatedObject(w, &s_min_size, [NSValue valueWithSize:w.minSize], OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        objc_setAssociatedObject(w, &s_content_min_size, [NSValue valueWithSize:w.contentMinSize], OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        w.minSize = NSMakeSize(64, 64);
        w.contentMinSize = NSMakeSize(64, 64);
    }
    ((void (*)(id, SEL, CGFloat))s_alpha)(w, @selector(setAlphaValue:), 0);
    ((void (*)(id, SEL, BOOL))s_ignores)(w, @selector(setIgnoresMouseEvents:), YES);
    w.hasShadow = NO;
}
/// A plain window again (one not on screen stays off it), its canvas drawn into it.
void reveal(NSWindow* w) {
    ((void (*)(id, SEL, CGFloat))s_alpha)(w, @selector(setAlphaValue:), 1);
    ((void (*)(id, SEL, BOOL))s_ignores)(w, @selector(setIgnoresMouseEvents:), NO);
    if (NSNumber* had = objc_getAssociatedObject(w, &s_shadow)) w.hasShadow = had.boolValue;
    if (NSValue* ms = objc_getAssociatedObject(w, &s_min_size)) w.minSize = ms.sizeValue;
    if (NSValue* cms = objc_getAssociatedObject(w, &s_content_min_size)) w.contentMinSize = cms.sizeValue;
    objc_setAssociatedObject(w, &s_shadow, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    objc_setAssociatedObject(w, &s_min_size, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    objc_setAssociatedObject(w, &s_content_min_size, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    for (auto& [v, c] : s_canvas) if (((__bridge NSView*)v).window == w) [(__bridge NSView*)v setNeedsDisplay:YES];
}
/// Before a window is put on screen, by any of AppKit's ways to do it: a frame of ours is transparent in the first picture of it already.
/// (Every way is looked at, not only orderWindow:relativeTo:, as nothing says that the others go through it.)
void ordering(NSWindow* w) { if (hosted(w) && (w.alphaValue > 0 || !w.ignoresMouseEvents || w.hasShadow)) conceal(w); }
void orderWindow(NSWindow* me, SEL s, NSWindowOrderingMode place, NSInteger other) {
    if (place != NSWindowOut) ordering(me);
    ((void (*)(id, SEL, NSWindowOrderingMode, NSInteger))s_order)(me, s, place, other);
}
void orderFront(NSWindow* me, SEL s, id from) { ordering(me); ((void (*)(id, SEL, id))s_orderFront)(me, s, from); }
void orderFrontRegardless(NSWindow* me, SEL s) { ordering(me); ((void (*)(id, SEL))s_orderFrontRegardless)(me, s); }
void makeKeyAndOrderFront(NSWindow* me, SEL s, id from) { ordering(me); ((void (*)(id, SEL, id))s_makeKeyFront)(me, s, from); }

void setFrame(NSWindow* me, SEL s, NSRect r, BOOL d) {
    if (!s_moving && s_place.count(me.windowNumber)) { fitSoon(me); return; }   // KiCad's own idea of the pane trails ours: ours counts
    ((void (*)(id, SEL, NSRect, BOOL))s_setFrame)(me, s, r, d);
    if (me.visible) ordering(me);   // one shown while it was too small to be an editor
}
/// The other two ways a window is given a size, held to the same rule: KiCad's window went to the pane's size by them, without its panels' room.
void setFrameAnimate(NSWindow* me, SEL s, NSRect r, BOOL d, BOOL a) {
    if (!s_moving && s_place.count(me.windowNumber)) { fitSoon(me); return; }
    ((void (*)(id, SEL, NSRect, BOOL, BOOL))s_setFrameAnimate)(me, s, r, d, a);
}
void setContentSize(NSWindow* me, SEL s, NSSize z) {
    if (!s_moving && s_place.count(me.windowNumber)) { fitSoon(me); return; }
    ((void (*)(id, SEL, NSSize))s_setContentSize)(me, s, z);
}
void setAlpha(NSWindow* me, SEL s, CGFloat a) { ((void (*)(id, SEL, CGFloat))s_alpha)(me, s, hosted(me) ? 0 : a); }
void setIgnores(NSWindow* me, SEL s, BOOL a) { ((void (*)(id, SEL, BOOL))s_ignores)(me, s, hosted(me) ? YES : a); }

// ---- the keyboard: Backplane's app stays the active one, and KiCad is told that its frame has the keys ----------------------------------

bool dialogOpen() {
    for (NSWindow* w in NSApp.windows)
        if (w.visible && w.alphaValue > 0 && (w.styleMask & NSWindowStyleMaskTitled) && !s_place.count(w.windowNumber)) return true;
    return false;
}
BOOL isKey(NSWindow* me, SEL s) { return (s_keys && me.windowNumber == s_keys && !((BOOL (*)(id, SEL))s_active)(NSApp, @selector(isActive))) || ((BOOL (*)(id, SEL))s_isKey)(me, s); }
NSWindow* keyWindow(NSApplication* me, SEL s) {
    NSWindow* w = ((NSWindow * (*)(id, SEL)) s_keyWindow)(me, s);
    return w || !s_keys ? w : [NSApp windowWithWindowNumber:s_keys];
}
BOOL isActive(NSApplication* me, SEL s) { return s_keys || ((BOOL (*)(id, SEL))s_active)(me, s); }
/// KiCad's own wish to be the active app: not for a frame nobody sees, which would take the keyboard from Backplane; for its dialogs.
bool mayActivate() { return (s_place.empty() && !unseenBirth()) || dialogOpen(); }
void activate(NSApplication* me, SEL s) { if (mayActivate()) ((void (*)(id, SEL))s_activate)(me, s); }
void activate2(NSApplication* me, SEL s, BOOL f) { if (mayActivate()) ((void (*)(id, SEL, BOOL))s_activate2)(me, s, f); }
void makeKey(NSWindow* me, SEL s) { if (!kept(me)) ((void (*)(id, SEL))s_makeKey)(me, s); }

void focus(NSInteger n, bool on) {
    NSInteger was = s_keys;
    if (on == (was == n)) return;
    s_keys = on ? n : (was == n ? 0 : was);
    if (was && was != s_keys) [[NSApp windowWithWindowNumber:was] resignKeyWindow];
    if (on) {
        NSWindow* w = [NSApp windowWithWindowNumber:n];
        [w becomeKeyWindow];
        if (NSView* v = biggest(w); v && w.firstResponder != v) [w makeFirstResponder:v];
    }
    SAY("keys %ld", (long)s_keys);
}

// ---- input ---------------------------------------------------------------------------------------------------------------------------

char s_at;   // on an event given by Backplane: where it is in KiCad's window
struct At { NSPoint p; NSInteger win; };
bool givenAt(NSEvent* e, At& a) {
    NSValue* v = objc_getAssociatedObject(e, &s_at);
    if (!v) return false;
    [v getValue:&a]; return true;
}
NSPoint locationInWindow(NSEvent* me, SEL s) { At a; return givenAt(me, a) ? a.p : ((NSPoint (*)(id, SEL))s_locInWin)(me, s); }
NSWindow* eventWindow(NSEvent* me, SEL s) { At a; return givenAt(me, a) ? [NSApp windowWithWindowNumber:a.win] : ((NSWindow * (*)(id, SEL)) s_evWin)(me, s); }
NSInteger eventWindowNumber(NSEvent* me, SEL s) { At a; return givenAt(me, a) ? a.win : ((NSInteger (*)(id, SEL))s_evWinNo)(me, s); }

NSEvent* unpack(const std::string& hex) {
    NSMutableData* d = [NSMutableData dataWithLength:hex.size() / 2];
    uint8_t* p = (uint8_t*)d.mutableBytes;
    auto n = [](char c) { return c <= '9' ? c - '0' : c - 'a' + 10; };
    for (size_t i = 0; i + 1 < hex.size(); i += 2) p[i / 2] = (uint8_t)(n(hex[i]) << 4 | n(hex[i + 1]));
    CGEventRef c = CGEventCreateFromData(nullptr, (__bridge CFDataRef)d);
    if (!c) return nil;
    NSEvent* e = [NSEvent eventWithCGEvent:c];
    CFRelease(c);
    return e;
}
NSMenu* s_menu = nil;   // a menu of KiCad's that is open: macOS gives it the pointer by itself, the keys and a press beside it come from here
bool pinned() { return s_pinned > 0 && now() < s_pinned; }
/// KiCad asks where the pointer is (wxGetMousePosition: +[NSEvent mouseLocation]) whenever it likes, not only at an event: while the pointer is over a panel
/// of Backplane's that lies over KiCad's unseen window, it went on lighting up what the board has under it. Then the answer is just outside
/// KiCad's frames, as it would be for a pointer on another window: near, so that what KiCad works out from it is no stranger than that. The
/// true place in every other case: over the canvas, in a drag that began there, a menu or a dialog of KiCad's open, no frame of ours.
NSPoint mouseLocation(id me, SEL s) {
    NSPoint p = ((NSPoint (*)(id, SEL))s_mouseLoc)(me, s);
    if (!NSThread.isMainThread || s_place.empty() || s_menu || (s_inside && !pinned()) || dialogOpen()) return p;
    if (pinned()) return s_pin;
    NSRect all = NSZeroRect;
    for (auto& [n, k] : s_place) if (NSWindow* w = [NSApp windowWithWindowNumber:n]; w.visible) all = NSUnionRect(all, w.frame);
    return NSPointInRect(p, all) ? NSMakePoint(NSMinX(all) - 4, NSMaxY(all) + 4) : p;
}
/// Backplane gives KiCad a right click it had kept: the pointer is on Backplane's menu by now, but KiCad selects and opens its menu where it
/// thinks the pointer is. It is held to the click's place until that menu has opened, a second at most.
void pin(NSWindow* w, double x, double y) {
    NSView* v = biggest(w);
    if (!v) return;
    s_pin = [w convertPointToScreen:[v convertPoint:NSMakePoint(x, v.isFlipped ? y : v.bounds.size.height - y) toView:nil]];
    s_pinned = now() + 1;
}
void mouse(NSWindow* w, double x, double y, NSEvent* e) {
    NSView* v = biggest(w);
    if (!v || !e) return;
    s_inside = true;
    if (pinned() && e.type == NSEventTypeMouseMoved) return;
    At a { [v convertPoint:NSMakePoint(x, v.isFlipped ? y : v.bounds.size.height - y) toView:nil], w.windowNumber };
    objc_setAssociatedObject(e, &s_at, [NSValue valueWithBytes:&a objCType:@encode(At)], OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    if (s_menu) {   // the press that closes a menu does nothing else, as everywhere on macOS
        if (e.type == NSEventTypeLeftMouseDown || e.type == NSEventTypeRightMouseDown) [s_menu cancelTracking];
        return;
    }
    switch (e.type) {
        case NSEventTypeLeftMouseDown: [v mouseDown:e]; break;
        case NSEventTypeLeftMouseUp: [v mouseUp:e]; break;
        case NSEventTypeRightMouseDown: [v rightMouseDown:e]; break;
        case NSEventTypeRightMouseUp: [v rightMouseUp:e]; break;
        case NSEventTypeOtherMouseDown: [v otherMouseDown:e]; break;
        case NSEventTypeOtherMouseUp: [v otherMouseUp:e]; break;
        case NSEventTypeLeftMouseDragged: [v mouseDragged:e]; break;
        case NSEventTypeRightMouseDragged: [v rightMouseDragged:e]; break;
        case NSEventTypeOtherMouseDragged: [v otherMouseDragged:e]; break;
        case NSEventTypeScrollWheel: [v scrollWheel:e]; break;
        case NSEventTypeMagnify: [v magnifyWithEvent:e]; break;
        default: [v mouseMoved:e];
    }
}
void cross(NSWindow* w, double x, double y, bool in) {
    s_inside = in;
    NSView* v = biggest(w);
    if (!v) return;
    NSPoint p = [v convertPoint:NSMakePoint(x, v.isFlipped ? y : v.bounds.size.height - y) toView:nil];
    NSEvent* e = [NSEvent enterExitEventWithType:in ? NSEventTypeMouseEntered : NSEventTypeMouseExited location:p modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
                                    windowNumber:w.windowNumber context:nil eventNumber:0 trackingNumber:0 userData:nullptr];
    if (in) [v mouseEntered:e]; else [v mouseExited:e];
}
void key(NSWindow* w, NSEvent* e) {
    if (!e) return;
    if (s_menu) {
        if (e.type == NSEventTypeKeyDown && e.keyCode == 53) [s_menu cancelTracking]; else [NSApp postEvent:e atStart:NO];
        return;
    }
    NSResponder* r = w.firstResponder ?: biggest(w);
    if (e.type == NSEventTypeFlagsChanged) { [r flagsChanged:e]; return; }
    if (e.type == NSEventTypeKeyUp) { [r keyUp:e]; return; }
    if ((e.modifierFlags & NSEventModifierFlagCommand) && ([w performKeyEquivalent:e] || [NSApp.mainMenu performKeyEquivalent:e])) return;
    [r keyDown:e];
}

void cursorSet(NSCursor* me, SEL s) {
    ((void (*)(id, SEL))s_cursorSet)(me, s);
    static NSCursor* last = nil;
    if (s_place.empty() || (last == me && !s_cursor_new) || !NSThread.isMainThread) return;
    NSImage* i = me.image;
    NSSize z = i.size;
    if (z.width < 1 || z.width > 128) return;
    NSBitmapImageRep* r = [[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nullptr pixelsWide:(NSInteger)z.width * 2 pixelsHigh:(NSInteger)z.height * 2 bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSCalibratedRGBColorSpace bytesPerRow:0 bitsPerPixel:0] autorelease];
    r.size = z;
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithBitmapImageRep:r];
    [i drawInRect:NSMakeRect(0, 0, z.width, z.height)];
    [NSGraphicsContext restoreGraphicsState];
    NSData* d = [r representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
    if (!d) return;
    [me retain]; [last release]; last = me; s_cursor_new = false;
    char b[96]; snprintf(b, sizeof b, "cursor %.1f %.1f %.1f %.1f ", me.hotSpot.x, me.hotSpot.y, z.width, z.height);
    std::string l = b; const uint8_t* p = (const uint8_t*)d.bytes;
    for (NSUInteger k = 0; k < d.length; k++) { snprintf(b, 3, "%02x", p[k]); l += b; }
    out(l);
}

/// wxWidgets slides KiCad's message bar in and out and runs an event loop until the slide ends, which for a window that is not seen may be
/// never (macOS runs no animation then): KiCad stood still at a board's opening. Every such animation is at its end when it starts.
void startAnimation(NSAnimation* me, SEL s) {
    if (![me isKindOfClass:[NSViewAnimation class]]) { ((void (*)(id, SEL))s_animate)(me, s); return; }
    [me retain];
    for (NSDictionary* d in ((NSViewAnimation*)me).viewAnimations) {
        id t = d[NSViewAnimationTargetKey]; NSValue* end = d[NSViewAnimationEndFrameKey]; NSString* fade = d[NSViewAnimationEffectKey];
        if (![t isKindOfClass:[NSView class]]) continue;
        if (end) ((NSView*)t).frame = end.rectValue;
        if (fade) ((NSView*)t).hidden = [fade isEqualToString:NSViewAnimationFadeOutEffect];
    }
    if ([(id)me.delegate respondsToSelector:@selector(animationDidEnd:)]) [me.delegate animationDidEnd:me];
    [me release];
}

void adopt(NSWindow* w, NSRect pane) {
    s_released.erase(w.windowNumber);
    if (s_free) {   // Backplane shows KiCad's frames again: the others go the way of this one before they are next put on screen
        s_free = false; s_released.clear();
        for (NSWindow* o in NSApp.windows) if (o != w) ordering(o);
    }
    bool first = !s_place.count(w.windowNumber);
    Place& p = s_place[w.windowNumber];
    if (!NSEqualSizes(p.pane.size, pane.size)) p.tries = 0;   // the person's resize, not KiCad's own to and fro
    p.pane = pane;
    if (first) {
        conceal(w);
        w.contentView.postsFrameChangedNotifications = YES;
        [w.contentView setNeedsDisplay:YES];
        SAY("adopt %ld", (long)w.windowNumber);
    }
    fit(w);
}

/// `dump` (BACKPLANE_KICAD_DEBUG only): the picture last given to Backplane, as a PNG.
void dump(NSWindow* w, const char* path) {
    NSView* v = biggest(w);
    if (!v || !s_debug) return;
    Canvas& c = canvas(v);
    id s = c.picture.contents;
    if (!s || CFGetTypeID((__bridge CFTypeRef)s) != IOSurfaceGetTypeID()) { SAY("dump: %s", c.picture ? "not a surface" : "nothing"); return; }
    CIImage* i = [[CIImage imageWithIOSurface:(__bridge IOSurfaceRef)s] imageByApplyingOrientation:kCGImagePropertyOrientationDownMirrored];
    NSBitmapImageRep* r = [[[NSBitmapImageRep alloc] initWithCIImage:i] autorelease];
    [[r representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:@(path) atomically:YES];
}

void words(NSView* v) {
    if ([v isKindOfClass:[NSTextField class]] || [v isKindOfClass:[NSButton class]]) SAY("  %s %s", object_getClassName(v), ([v isKindOfClass:[NSButton class]] ? ((NSButton*)v).title : ((NSTextField*)v).stringValue).UTF8String);
    for (NSView* k in v.subviews) words(k);
}

/// Backplane is gone and KiCad was not started for it alone: the frames are plain windows as the fork places them, at once. They are seen
/// again a moment later: the hub's word to hide one (its page was left) comes by another way than the end of this link, and a frame made
/// visible before it would show over whatever Backplane has there now. A Backplane back within that moment keeps them.
void showLet() {
    if (s_client >= 0) return;   // (its own end shows them)
    auto was = std::move(s_let); s_let.clear();
    for (NSInteger n : was) if (NSWindow* w = [NSApp windowWithWindowNumber:n]) reveal(w);
}
void noInput() { if (s_keys) focus(s_keys, false); s_inside = false; s_pinned = 0; }
void ended() {
    noInput();
    if (s_hosted_env || s_place.empty()) return;   // as they are, places and all, for the Backplane that comes next
    for (auto& [n, p] : s_place) s_let.push_back(n);
    s_place.clear();
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 400 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{ showLet(); });
}
/// `release`: Backplane says that KiCad shows frame `n` itself from now on, or (0) every frame it has and will have (Classic, a window of its own).
void release(NSInteger n) {
    if (!n || n == s_keys) noInput();
    std::vector<NSWindow*> ws;
    for (NSWindow* w in NSApp.windows) if (n ? w.windowNumber == n : hosted(w)) ws.push_back(w);
    if (!n) { s_free = true; s_place.clear(); s_let.clear(); }
    for (NSWindow* w : ws) { s_released.insert(w.windowNumber); s_place.erase(w.windowNumber); reveal(w); }
    SAY("release %ld: %zu", (long)n, ws.size());
}

void line(const std::string& l) {
    if (l.rfind("windows", 0) == 0 && s_debug) {
        for (NSWindow* w in NSApp.windows) { SAY("window %ld '%s' alpha %.1f seen %d canvas %d %s", (long)w.windowNumber, w.title.UTF8String, w.alphaValue, !!(w.occlusionState & NSWindowOcclusionStateVisible), biggest(w) != nil, NSStringFromRect(w.frame).UTF8String); if (w.frame.size.width < 700) words(w.contentView); }
        return;
    }
    char verb[12] = {}; long win = 0; int at = 0;
    if (sscanf(l.c_str(), "%11s %ld %n", verb, &win, &at) < 2) return;
    if (!strcmp(verb, "release")) { release(win); return; }
    NSWindow* w = [NSApp windowWithWindowNumber:win];
    if (!w) { SAY("no window %ld for %s", win, verb); return; }
    std::string v = verb; const char* rest = l.c_str() + at;
    double x = 0, y = 0, a = 0, b = 0; int n = 0;
    if (v == "rect" && sscanf(rest, "%lf %lf %lf %lf", &x, &y, &a, &b) == 4 && a > 1 && b > 1) adopt(w, NSMakeRect(x, y, a, b));
    else if (v == "ev" && sscanf(rest, "%lf %lf %n", &x, &y, &n) == 2) mouse(w, x, y, unpack(rest + n));
    else if ((v == "in" || v == "out") && sscanf(rest, "%lf %lf", &x, &y) == 2) cross(w, x, y, v == "in");
    else if (v == "pin" && sscanf(rest, "%lf %lf", &x, &y) == 2) pin(w, x, y);
    else if (v == "dump") dump(w, rest);
    else if (v == "key") key(w, unpack(rest));
    else if (v == "esc") {
        double t = NSProcessInfo.processInfo.systemUptime;
        NSEvent* d = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:0 timestamp:t windowNumber:win context:nil characters:@"\x1b" charactersIgnoringModifiers:@"\x1b" isARepeat:NO keyCode:53];
        NSEvent* u = [NSEvent keyEventWithType:NSEventTypeKeyUp location:NSZeroPoint modifierFlags:0 timestamp:t windowNumber:win context:nil characters:@"\x1b" charactersIgnoringModifiers:@"\x1b" isARepeat:NO keyCode:53];
        key(w, d); key(w, u);
    }
    else if (v == "focus") focus(win, rest[0] == '1');
}

void serve() {
    char dir[1024]; confstr(_CS_DARWIN_USER_TEMP_DIR, dir, sizeof dir);
    std::string path = std::string(dir) + "bp-kicadhost-" + std::to_string(getpid()) + ".sock";
    for (NSString* f in [NSFileManager.defaultManager contentsOfDirectoryAtPath:@(dir) error:nil]) {   // those of KiCads that have ended
        int of = 0;
        if (sscanf(f.UTF8String, "bp-kicadhost-%d.sock", &of) == 1 && kill(of, 0) && errno == ESRCH) unlink((std::string(dir) + f.UTF8String).c_str());
    }
    sockaddr_un a {}; a.sun_family = AF_UNIX;
    if (path.size() >= sizeof a.sun_path) return;
    strcpy(a.sun_path, path.c_str());
    unlink(path.c_str());
    int s = socket(AF_UNIX, SOCK_STREAM, 0);
    mode_t m = umask(0077);
    int bad = bind(s, (sockaddr*)&a, sizeof a);
    umask(m);
    if (bad || listen(s, 1)) return;
    for (;;) {
        int c = accept(s, nullptr, nullptr);
        if (c < 0) continue;
        uid_t u = 0; gid_t g = 0;
        if (getpeereid(c, &u, &g) || u != getuid()) { close(c); continue; }
        int yes = 1; setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof yes);
        { std::lock_guard<std::mutex> k(s_lock); s_client = c; }
        dispatch_async(dispatch_get_main_queue(), ^{ s_cursor_new = true; for (auto& [v, k] : s_canvas) announce((__bridge NSView*)v, k, true); });
        std::string buf; char b[65536];
        for (ssize_t n; (n = read(c, b, sizeof b)) > 0;) {
            buf.append(b, (size_t)n);
            std::vector<std::string> ls; size_t from = 0;
            for (size_t e; (e = buf.find('\n', from)) != std::string::npos; from = e + 1) {
                std::string l = buf.substr(from, e - from);
                if (l.rfind("rect ", 0) == 0 && !ls.empty() && ls.back().rfind("rect ", 0) == 0) ls.back() = l; else ls.push_back(l);   // of a burst, the last
            }
            buf.erase(0, from);
            if (ls.empty()) continue;
            auto* all = new std::vector<std::string>(std::move(ls));
            // in every run loop mode: a menu or a dialog of KiCad's runs its own
            CFRunLoopPerformBlock(CFRunLoopGetMain(), kCFRunLoopCommonModes, ^{ @autoreleasepool { for (auto& l : *all) line(l); } delete all; });
            CFRunLoopWakeUp(CFRunLoopGetMain());
        }
        { std::lock_guard<std::mutex> k(s_lock); s_client = -1; }
        close(c);
        // the same way as the lines, so after the last of them (a `release` just before the end)
        CFRunLoopPerformBlock(CFRunLoopGetMain(), kCFRunLoopCommonModes, ^{ if (s_client < 0) ended(); });
        CFRunLoopWakeUp(CFRunLoopGetMain());
    }
}

__attribute__((constructor)) void start() {
    unsetenv("DYLD_INSERT_LIBRARIES");   // KiCad's own children go without
    s_all = getenv("BPHOST_ALL"); s_debug = getenv("BACKPLANE_KICAD_DEBUG"); s_hosted_env = getenv("BACKPLANE_KICAD_HOSTED") != nullptr;
    if (s_debug) { char d[1024]; confstr(_CS_DARWIN_USER_TEMP_DIR, d, sizeof d); s_log = fopen((std::string(d) + "bp-kicadhost.log").c_str(), "w"); }
    Class c = NSClassFromString(@"CAContext");
    if (!c || ![c respondsToSelector:@selector(contextWithCGSConnection:options:)]) return;
    s_flush = swap([NSOpenGLContext class], @selector(flushBuffer), (IMP)flushBuffer);
    s_drawable = swap([CAMetalLayer class], @selector(nextDrawable), (IMP)nextDrawable);
    s_setFrame = swap([NSWindow class], @selector(setFrame:display:), (IMP)setFrame);
    s_setFrameAnimate = swap([NSWindow class], @selector(setFrame:display:animate:), (IMP)setFrameAnimate);
    s_setContentSize = swap([NSWindow class], @selector(setContentSize:), (IMP)setContentSize);
    s_alpha = swap([NSWindow class], @selector(setAlphaValue:), (IMP)setAlpha);
    s_ignores = swap([NSWindow class], @selector(setIgnoresMouseEvents:), (IMP)setIgnores);
    s_order = swap([NSWindow class], @selector(orderWindow:relativeTo:), (IMP)orderWindow);
    s_orderFront = swap([NSWindow class], @selector(orderFront:), (IMP)orderFront);
    s_orderFrontRegardless = swap([NSWindow class], @selector(orderFrontRegardless), (IMP)orderFrontRegardless);
    s_makeKeyFront = swap([NSWindow class], @selector(makeKeyAndOrderFront:), (IMP)makeKeyAndOrderFront);
    s_mouseLoc = swap(object_getClass([NSEvent class]), @selector(mouseLocation), (IMP)mouseLocation);   // a class method: of the metaclass
    s_isKey = swap([NSWindow class], @selector(isKeyWindow), (IMP)isKey);
    s_makeKey = swap([NSWindow class], @selector(makeKeyWindow), (IMP)makeKey);
    s_keyWindow = swap([NSApplication class], @selector(keyWindow), (IMP)keyWindow);
    s_active = swap([NSApplication class], @selector(isActive), (IMP)isActive);
    if ([NSApplication instancesRespondToSelector:@selector(activate)]) s_activate = swap([NSApplication class], @selector(activate), (IMP)activate);
    s_activate2 = swap([NSApplication class], @selector(activateIgnoringOtherApps:), (IMP)activate2);
    s_cursorSet = swap([NSCursor class], @selector(set), (IMP)cursorSet);
    s_locInWin = swap([NSEvent class], @selector(locationInWindow), (IMP)locationInWindow);
    s_evWin = swap([NSEvent class], @selector(window), (IMP)eventWindow);
    s_animate = swap([NSAnimation class], @selector(startAnimation), (IMP)startAnimation);
    s_evWinNo = swap([NSEvent class], @selector(windowNumber), (IMP)eventWindowNumber);
    [NSNotificationCenter.defaultCenter addObserverForName:NSViewFrameDidChangeNotification object:nil queue:nil usingBlock:^(NSNotification* n) {
        NSView* v = n.object;
        if (!s_moving && s_canvas.count((__bridge void*)v) && v.window) fitSoon(v.window);
    }];
    [NSNotificationCenter.defaultCenter addObserverForName:NSMenuDidBeginTrackingNotification object:nil queue:nil usingBlock:^(NSNotification* n) { if (!s_menu) s_menu = [n.object retain]; }];
    [NSNotificationCenter.defaultCenter addObserverForName:NSMenuDidEndTrackingNotification object:nil queue:nil usingBlock:^(NSNotification* n) { if (n.object == s_menu) { [s_menu release]; s_menu = nil; s_pinned = 0; } }];
    // nobody sees its window, and it must answer as if somebody did
    [[NSProcessInfo.processInfo beginActivityWithOptions:NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical reason:@"shown inside Backplane"] retain];
    [NSThread detachNewThreadWithBlock:^{ serve(); }];
    SAY("ready in %d", getpid());
}
}
