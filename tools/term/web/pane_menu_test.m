// Run on macOS with node --test pane_menu.test.mjs
// An in-process fixture. No shell, network, real key presses or pasteboard.
#import "pane_menu.h"
#include <assert.h>

// Exercise AppKit's tracking loop in this process only. No real actions run.
static void verifyTracking(NSArray<NSString *> *entries) {
    NSWindow *owner = [[NSWindow alloc] initWithContentRect:NSMakeRect(40,100,360,400)
        styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
    [owner orderFront:nil];
    NSPoint point = NSMakePoint(120,400);
    NSArray *sequences = @[@"\033", @"s\uF703\r", @"s\uF703\uF702\r", @"m\uF703\uF701\r",
                           @"m\uF703\033\033", @"w"];
    NSArray *expected = @[@0,@6,@5,@8,@0,@12];
    for (NSUInteger i = 0; i < sequences.count; ++i) {
        NSString *keys = sequences[i];
        for (NSUInteger k=0; k<keys.length; ++k) {
            NSString *c = [keys substringWithRange:NSMakeRange(k,1)];
            NSEvent *event = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
                modifierFlags:[c isEqual:@"w"] ? NSEventModifierFlagCommand : 0
                timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:owner.windowNumber context:nil
                characters:c charactersIgnoringModifiers:c isARepeat:NO keyCode:0];
            [NSApp postEvent:event atStart:NO];
        }
        uint32_t tag = hsmChoosePaneAction(owner,point,entries,YES,YES);
        assert(tag == [expected[i] unsignedIntValue]);
    }
    [owner orderOut:nil];
}

static void verifyMenu(void) {
    NSArray *entries = @[@"Paste\v⌘V",@"Copy link to chat\v⌥⇧⌘C",@"Copy pane ID",@"-",
                         @"Split right",@"Split down",@"Move\tNew tab",@"Move\tWindow…",
                         @"Park\v⌃⇧↓",@"Record pane",@"-",@"Close\v⌘W"];
    HsmPaneList *menu = [[HsmPaneList alloc] initWithEntries:entries dark:YES parent:YES];
    assert(menu.agent && menu.items.count == 9 && menu.rules.count == 3);
    assert(NSHeight(menu.frame)==235 && NSWidth(menu.frame)==225);
    assert(menu.items[0].tag == 1 && menu.items.lastObject.tag == 12);
    assert([menu.items[0].shortcut isEqual:@"⌘V"]);
    assert([menu actionForKey:@"v" modifiers:NSEventModifierFlagCommand] == 1);
    assert([menu actionForKey:@"w" modifiers:0] == 0);
    assert([menu actionForKey:@"w" modifiers:NSEventModifierFlagCommand | NSEventModifierFlagShift] == 0);
    assert([menu actionForKey:@"C" modifiers:NSEventModifierFlagOption | NSEventModifierFlagShift | NSEventModifierFlagCommand] == 2);
    assert([menu actionForKey:@"\uF701" modifiers:NSEventModifierFlagControl | NSEventModifierFlagShift | NSEventModifierFlagFunction] == 9);
    assert([menu.items[4].accessibilityLabel isEqual:@"Split down"]);
    assert(NSMinY(menu.items[3].frame)==NSMinY(menu.items[4].frame));
    assert(!NSIntersectsRect(menu.items[3].frame,menu.items[4].frame));
    HsmPaneList *move = [[HsmPaneList alloc] initWithEntries:menu.items[5].children dark:YES parent:NO];
    assert(move.items.count == 2 && move.items[0].tag==7 && move.items[1].tag==8);
    [move.items[1] performClick:nil];
    assert(move.chosen==8);
    [menu.items[4] performClick:nil];
    assert(menu.chosen==6);
    NSArray *rows = @[@"Paste",@"Select all",@"Copy pane ID",@"-",@"Split right",@"Split down",
                      @"Picture in picture",@"Zoom",@"Move\tLeft",@"Move\tNew tab",@"Park",@"-",
                      @"Find in scrollback",@"Open scrollback in editor",@"Clear screen and scrollback\v⇧⌘K",
                      @"Record pane",@"Restart shell",@"-",@"Close"];
    HsmPaneList *term = [[HsmPaneList alloc] initWithEntries:rows dark:NO parent:YES];
    assert(!term.agent && term.items.count==15 && NSHeight(term.frame)==379);
    assert(NSWidth(term.frame)==275.5 && term.items.lastObject.tag==19);
    assert(hsmMenuReveal(0).scale == .98 && hsmMenuReveal(0).lift == 3.5);
    assert(hsmMenuReveal(.2).scale == 1 && hsmMenuReveal(1).alpha == 1);
    for (int ms=0; ms<200; ms++) {
        HsmPanePose a = hsmMenuReveal(ms*.001), b = hsmMenuReveal((ms+1)*.001);
        assert(a.alpha <= b.alpha && a.scale <= b.scale && a.lift >= b.lift);
    }
    assert(fabs(hsmMenuReveal(.033).alpha - .94)<.001);
    assert(fabs(hsmMenuReveal(.050).scale - .9957)<.0001);
    NSEventModifierFlags mods;
    assert([hsmMenuKey(@"⇧⌘↵", &mods) isEqual:@"\r"]);
    assert(mods == (NSEventModifierFlagCommand | NSEventModifierFlagShift));
    verifyTracking(entries);
}
int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        verifyMenu();
    }
    return 0;
}
