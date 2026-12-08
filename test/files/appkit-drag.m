// Compile on macOS with clang -fobjc-arc -framework AppKit, linking drag_mac.m.
// BP_TEST_FILE must name the absolute path of an existing test file.
// Events stay inside the test application and never move the system pointer.
#import <AppKit/AppKit.h>
#import <stdio.h>
extern BOOL bp_files_drag(NSView *, const char *, size_t);
@interface Probe : NSView
@end
@implementation Probe
- (void)mouseDown:(NSEvent *)e {}
- (void)mouseDragged:(NSEvent *)e {
    NSString *path = NSProcessInfo.processInfo.environment[@"BP_TEST_FILE"];
    if (!bp_files_drag(self,path.fileSystemRepresentation,strlen(path.fileSystemRepresentation))) { fprintf(stderr,"AppKit declined session\n"); exit(2); }
    NSPasteboard *pb = [NSPasteboard pasteboardWithName:NSPasteboardNameDrag];
    NSURL *url = [[pb readObjectsForClasses:@[[NSURL class]] options:@{NSPasteboardURLReadingFileURLsOnlyKey:@YES}] firstObject];
    fprintf(stderr,"AppKit drag pasteboard contains expected file URL: %d\n",[url.path isEqualToString:path]);
    exit([url.path isEqualToString:path] ? 0 : 3);
}
@end
@interface ProbeApplication : NSApplication
@end
@implementation ProbeApplication
- (void)sendEvent:(NSEvent *)event {
    if (event.type == NSEventTypeLeftMouseDragged && [event.window.contentView isKindOfClass:Probe.class]) {
        [event.window.contentView mouseDragged:event];
        return;
    }
    [super sendEvent:event];
}
@end
int main(void) { @autoreleasepool {
    NSString *file = NSProcessInfo.processInfo.environment[@"BP_TEST_FILE"];
    if (!file.isAbsolutePath || ![NSFileManager.defaultManager fileExistsAtPath:file]) return 5;
    [ProbeApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    [NSApp finishLaunching];
    NSWindow *win = [[NSWindow alloc] initWithContentRect:NSMakeRect(0,0,80,60) styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
    win.contentView = [[Probe alloc] initWithFrame:NSMakeRect(0,0,80,60)];
    [win orderBack:nil];
    for (NSNumber *kind in @[@(NSEventTypeLeftMouseDown), @(NSEventTypeLeftMouseDragged)]) {
        NSEvent *e=[NSEvent mouseEventWithType:kind.unsignedIntegerValue location:NSMakePoint(20,20) modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:win.windowNumber context:nil eventNumber:1 clickCount:1 pressure:1.0];
        [NSApp postEvent:e atStart:NO];
    }
    [NSTimer scheduledTimerWithTimeInterval:4 repeats:NO block:^(NSTimer *t){fprintf(stderr,"No session callback\n");exit(4);}];
    [NSApp run];
    return 1;
} }
