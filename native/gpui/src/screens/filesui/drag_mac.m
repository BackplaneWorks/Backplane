#import <AppKit/AppKit.h>

@interface BPFilesDragSource : NSObject <NSDraggingSource>
@end

@implementation BPFilesDragSource
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
 sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return context == NSDraggingContextOutsideApplication ? NSDragOperationCopy : NSDragOperationNone;
}
@end

// Called synchronously from the GPUI row gesture on the main thread.
BOOL bp_files_drag(NSView *view, const char *path, size_t length) {
    NSEvent *event = NSApp.currentEvent;
    if (!view.window || event.window != view.window || event.type != NSEventTypeLeftMouseDragged) return NO;
    NSString *name = [[NSFileManager defaultManager] stringWithFileSystemRepresentation:path length:length];
    if (!name) return NO;
    NSURL *url = [NSURL fileURLWithPath:name];
    NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:url];
    NSPoint location = [view convertPoint:event.locationInWindow fromView:nil];
    NSImage *icon = [NSWorkspace.sharedWorkspace iconForFile:name];
    [item setDraggingFrame:NSMakeRect(location.x - 16, location.y - 16, 32, 32) contents:icon];
    static BPFilesDragSource *source;
    if (!source) source = [[BPFilesDragSource alloc] init];
    return [view beginDraggingSessionWithItems:@[item] event:event source:source] != nil;
}
