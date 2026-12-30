// Takes files dragged from the Finder onto a window of the terminal. A clear
// view lies over the window and only answers to drags: the mouse passes through.
#import <AppKit/AppKit.h>

extern uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b);

@interface HsmDrop : NSView
@property(nonatomic) uint64_t host, wake;
/// What was dropped and not yet taken: where, then each path, NUL between.
@property(nonatomic, strong) NSMutableData *held;
@end

@implementation HsmDrop

- (NSView *)hitTest:(NSPoint)p { (void)p; return nil; }

- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)d {
    return [d.draggingPasteboard canReadObjectForClasses:@[ NSURL.class ] options:@{NSPasteboardURLReadingFileURLsOnlyKey : @YES}] ? NSDragOperationCopy : NSDragOperationNone;
}

- (BOOL)performDragOperation:(id<NSDraggingInfo>)d {
    NSArray<NSURL *> *files = [d.draggingPasteboard readObjectsForClasses:@[ NSURL.class ] options:@{NSPasteboardURLReadingFileURLsOnlyKey : @YES}];
    if (files.count == 0) return NO;
    // Window places count from the bottom; the terminal counts from the top.
    NSPoint at = [self convertPoint:d.draggingLocation fromView:nil];
    double y = self.isFlipped ? at.y : self.bounds.size.height - at.y;
    NSMutableData *held = [[[NSString stringWithFormat:@"%.0f %.0f", at.x, y] dataUsingEncoding:NSUTF8StringEncoding] mutableCopy];
    for (NSURL *u in files) {
        [held appendBytes:"" length:1];
        const char *path = u.fileSystemRepresentation;
        [held appendBytes:path length:strlen(path)];
    }
    _held = held;
    blood_ui_post_event(_host, _wake, 0, 0, 0);
    return YES;
}

@end

static NSMapTable<NSNumber *, HsmDrop *> *drops(void) {
    static NSMapTable *all;
    if (!all) all = [NSMapTable strongToWeakObjectsMapTable];
    return all;
}

/// Watches the window that has the keyboard for drops, once. Answers whether it
/// is watched.
uint32_t hsm_drop_watch(uint64_t host, uint64_t wake) {
    if ([drops() objectForKey:@(host)]) return 1;
    NSWindow *win = NSApp.keyWindow ?: NSApp.mainWindow;
    if (!win.contentView) return 0;
    // One window is watched for one host.
    for (NSView *v in win.contentView.subviews) if ([v isKindOfClass:HsmDrop.class]) return 0;
    HsmDrop *d = [[HsmDrop alloc] initWithFrame:win.contentView.bounds];
    d.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    d.host = host;
    d.wake = wake;
    [d registerForDraggedTypes:@[ NSPasteboardTypeFileURL ]];
    [win.contentView addSubview:d];
    [drops() setObject:d forKey:@(host)];
    return 1;
}

/// Copies what was dropped into `into` and forgets it; how many bytes that was.
uint64_t hsm_drop_take(uint64_t host, char *into, uint64_t room) {
    HsmDrop *d = [drops() objectForKey:@(host)];
    uint64_t n = d.held.length;
    if (n == 0 || n > room) { d.held = nil; return 0; }
    memcpy(into, d.held.bytes, n);
    d.held = nil;
    return n;
}
