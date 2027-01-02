// testhost PID OUT_PREFIX: shows PID's canvas in a window of this process, resizes it, clicks and zooms in it, and writes pictures of its own window.
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#include <dlfcn.h>
#include <string>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
@interface CALayerHost : CALayer
@property uint32_t contextId;
@end
static int s; static long win; static CALayerHost* host; static NSWindow* w; static NSString* out;
static void put(NSString* f) { std::string l = std::string(f.UTF8String) + "\n"; write(s, l.data(), l.size()); }
static void rect() { NSRect r = [w convertRectToScreen:NSInsetRect(w.contentView.bounds, 40, 40)]; put([NSString stringWithFormat:@"rect %ld %f %f %f %f", win, r.origin.x, NSScreen.screens[0].frame.size.height - NSMaxY(r), r.size.width, r.size.height]);
  [CATransaction begin]; [CATransaction setDisableActions:YES]; host.superlayer.frame = NSInsetRect(w.contentView.bounds, 40, 40); host.position = CGPointMake(0, host.superlayer.bounds.size.height); [CATransaction commit]; }
static void shot(NSString* n) { put([NSString stringWithFormat:@"dump %ld %@-%@-canvas.png", win, out, n]); auto f = (CGImageRef (*)(CGRect, uint32_t, uint32_t, uint32_t))dlsym(RTLD_DEFAULT, "CGWindowListCreateImage"); CGImageRef i = f ? f(CGRectNull, 1 << 3, (uint32_t)w.windowNumber, 1) : nullptr;
  if (!i) { printf("shot %s: none\n", n.UTF8String); return; } NSBitmapImageRep* r = [[NSBitmapImageRep alloc] initWithCGImage:i]; [[r representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:[NSString stringWithFormat:@"%@-%@.png", out, n] atomically:YES]; printf("shot %s %ldx%ld\n", n.UTF8String, (long)r.pixelsWide, (long)r.pixelsHigh); fflush(stdout); }
static void ev(CGEventRef e, double x, double y) { NSData* d = CFBridgingRelease(CGEventCreateData(nullptr, e)); NSMutableString* h = [NSMutableString string]; for (NSUInteger i = 0; i < d.length; i++) [h appendFormat:@"%02x", ((uint8_t*)d.bytes)[i]]; put([NSString stringWithFormat:@"ev %ld %f %f %@", win, x, y, h]); CFRelease(e); }
static void later(double t, void (^b)()) { dispatch_after(dispatch_time(0, (int64_t)(t * 1e9)), dispatch_get_main_queue(), b); }
int main(int c, char** v) { @autoreleasepool {
  int pid = atoi(v[1]); out = @(v[2]); [NSApplication sharedApplication]; NSApp.activationPolicy = NSApplicationActivationPolicyAccessory;
  w = [[NSWindow alloc] initWithContentRect:NSMakeRect(60, 80, 900, 640) styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskResizable backing:NSBackingStoreBuffered defer:NO]; w.title = @"kicadhost test"; w.contentView.wantsLayer = YES; w.contentView.layer.backgroundColor = NSColor.darkGrayColor.CGColor; [w orderFront:nil];
  CALayer* clip = [CALayer layer]; clip.masksToBounds = YES; clip.anchorPoint = CGPointZero; host = [NSClassFromString(@"CALayerHost") layer]; host.anchorPoint = CGPointZero; [clip addSublayer:host]; [w.contentView.layer addSublayer:clip];
  char dir[1024]; confstr(_CS_DARWIN_USER_TEMP_DIR, dir, sizeof dir); sockaddr_un a{}; a.sun_family = AF_UNIX; snprintf(a.sun_path, sizeof a.sun_path, "%sbp-kicadhost-%d.sock", dir, pid); s = socket(AF_UNIX, SOCK_STREAM, 0); if (connect(s, (sockaddr*)&a, sizeof a)) { perror("connect"); return 1; }
  [NSThread detachNewThreadWithBlock:^{ FILE* f = fdopen(dup(s), "r"); char* l = nullptr; size_t n = 0; while (getline(&l, &n, f) > 0) { long wi; unsigned id; double cw, ch; if (sscanf(l, "canvas %ld %u %lf %lf", &wi, &id, &cw, &ch) == 4) { printf("%.2f %s", CACurrentMediaTime(), l); fflush(stdout); dispatch_async(dispatch_get_main_queue(), ^{ bool first = !win; win = wi; if (host.contextId != id) host.contextId = id; if (first) rect(); }); } else printf("%.30s\n", l); } printf("closed\n"); exit(0); }];
  later(4, ^{ put(@"windows"); }); later(5, ^{ shot(@"1"); });
  for (int i = 0; i < 40; i++) later(6 + i * .016, ^{ [w setContentSize:NSMakeSize(900 + i * 8, 640 + i * 4)]; rect(); if (i == 20) shot(@"mid"); });
  later(8, ^{ shot(@"2"); put([NSString stringWithFormat:@"focus %ld 1", win]); put([NSString stringWithFormat:@"in %ld 300 300", win]); });
  later(8.2, ^{ for (int i = 0; i < 12; i++) later(i * .03, ^{ ev(CGEventCreateScrollWheelEvent(nullptr, kCGScrollEventUnitLine, 1, 3), 420, 330); }); });
  later(9.5, ^{ shot(@"3zoom"); for (int k = 0; k < 2; k++) { CGEventRef e = CGEventCreateMouseEvent(nullptr, k ? kCGEventLeftMouseUp : kCGEventLeftMouseDown, CGPointMake(500, 500), kCGMouseButtonLeft); CGEventSetIntegerValueField(e, kCGMouseEventClickState, 1); ev(e, 420, 330); } });
  later(11, ^{ shot(@"4click"); exit(0); });
  [NSApp run]; } }
