// Takes files dragged from the Finder onto a window of the terminal. A clear
// view lies over the window and only answers to drags: the mouse passes through.
#import <AppKit/AppKit.h>

extern uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b);

@interface HsmDrop : NSView
@property(nonatomic) uint64_t host, wake;
/// What was dropped and not yet taken: where, then each path, NUL between.
@property(nonatomic, strong) NSMutableData *held;
@property(nonatomic, strong) id contextMonitor;
@property(nonatomic) NSInteger choice;
@end

@implementation HsmDrop

- (void)dealloc {
    if (_contextMonitor) [NSEvent removeMonitor:_contextMonitor];
}

- (void)choose:(NSMenuItem *)item { self.choice = item.tag; }

// Blood forwards secondary clicks to AppKit, not to the terminal's left
// button handler. Leave native siblings such as WebKit in charge of theirs.
- (void)watchContextClicks {
    __weak HsmDrop *weak = self;
    self.contextMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskRightMouseDown
        handler:^NSEvent *(NSEvent *event) {
            HsmDrop *view = weak;
            if (!view || !event.window || event.window != view.window) return event;
            NSView *content = view.window.contentView;
            NSView *hit = [content hitTest:event.locationInWindow];
            for (NSView *v = hit; v; v = v.superview)
                if ([v isKindOfClass:NSClassFromString(@"WKWebView")] || [v isKindOfClass:NSText.class]) return event;
            NSPoint at = [view convertPoint:event.locationInWindow fromView:nil];
            if (!NSPointInRect(at, view.bounds)) return event;
            CGFloat top = view.isFlipped ? at.y : NSHeight(view.bounds) - at.y;
            if (!blood_ui_post_event(view.host, view.wake, 1, lround(at.x * 16), lround(top * 16))) return event;
            return nil;
        }];
}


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
    [d watchContextClicks];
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

#include "limits_menu.h"
#include "pane_menu.h"

/// Show the options for the live hit target. One-based choice, zero for cancel.
uint32_t hsm_drop_menu(uint64_t host, double x, double y, uint32_t presentation, const char *bytes, uint64_t len) {
    HsmDrop *view = [drops() objectForKey:@(host)];
    if (!view.window || !len) return 0;
    NSString *labels = [[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
    NSArray<NSString *> *entries = [labels componentsSeparatedByString:@"\n"];
    if (presentation && !NSWorkspace.sharedWorkspace.accessibilityDisplayShouldIncreaseContrast) {
        NSPoint anchor = NSMakePoint(x, view.isFlipped ? y : NSHeight(view.bounds) - y);
        NSPoint point = [view.window convertPointToScreen:[view convertPoint:anchor toView:nil]];
        return hsmChoosePaneAction(view.window, point, entries, (presentation & 2) != 0, (presentation & 4) != 0);
    }
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@""];
    NSInteger index = 0;
    NSMutableDictionary<NSString *, NSMenu *> *groups = [NSMutableDictionary dictionary];
    for (NSString *raw in entries) {
        ++index;
        if ([raw isEqual:@"-"]) { [menu addItem:NSMenuItem.separatorItem]; continue; }
        if (hsm_limit_menu_item(menu, raw, index, view)) continue;
        NSArray *parts = [raw componentsSeparatedByString:@"\v"];
        NSString *label = parts.firstObject;
        NSMenu *target = menu;
        NSRange split = [label rangeOfString:@"\t"];
        if (split.location != NSNotFound) {
            NSString *group = [label substringToIndex:split.location];
            label = [label substringFromIndex:NSMaxRange(split)];
            target = groups[group];
            if (!target) {
                target = [[NSMenu alloc] initWithTitle:group];
                groups[group] = target;
                [menu addItemWithTitle:group action:nil keyEquivalent:@""].submenu = target;
            }
        }
        BOOL checked = [label hasPrefix:@"✓  "];
        if (checked) label = [label substringFromIndex:3];
        NSMenuItem *item = [target addItemWithTitle:label action:@selector(choose:) keyEquivalent:@""];
        if (checked) item.state = NSControlStateValueOn;
        if (parts.count > 1) {
            NSEventModifierFlags mods;
            NSString *key = hsmMenuKey(parts.lastObject, &mods);
            if (key.length == 1 && mods) {
                item.keyEquivalent = key.lowercaseString;
                item.keyEquivalentModifierMask = mods;
            } else if (key.length) {
                item.title = [NSString stringWithFormat:@"%@    %@", label, parts.lastObject];
            }
        }
        item.tag = index;
        item.target = view;
    }
    view.choice = 0;
    [menu popUpMenuPositioningItem:nil atLocation:NSMakePoint(x, view.isFlipped ? y : NSHeight(view.bounds) - y) inView:view];
    return (uint32_t)view.choice;
}
