// An AppKit popup for pane actions. The Blood menu owns eligibility, order,
// key bindings and dispatch. Keep its one-based indices even for paired
// split buttons and nested Move entries. Other menus keep native tracking.
#pragma once
#import "pane_icons.h"
#import <CoreText/CoreText.h>
#import <QuartzCore/QuartzCore.h>

static NSColor *hsmMenuColor(unsigned rgb, CGFloat alpha) {
    return [NSColor colorWithSRGBRed:((rgb >> 16) & 255) / 255.0 green:((rgb >> 8) & 255) / 255.0
                               blue:(rgb & 255) / 255.0 alpha:alpha];
}

// Fit the top and bottom label baselines separately from the ink brightness.
// At the first visible frame the popup is 2% smaller and 3.5 pt higher.
// Interpolate samples instead of making the animation depend on frame count.
typedef struct { CGFloat alpha, scale, lift; } HsmPanePose;

static HsmPanePose hsmMenuReveal(NSTimeInterval elapsed) {
    static const struct { double ms; HsmPanePose pose; } keys[] = {
        {0,   {.42, .9800, 3.5}},
        {16,  {.82, .9875, 2.0}},
        {33,  {.94, .9930, 1.0}},
        {50,  {.98, .9957,  .5}},
        {67,  {.99, .9980,  .3}},
        {100, {1,   .9990,  .1}},
        {117, {1,   .9995,   0}},
        {200, {1,   1,       0}}
    };
    double ms = MAX(0,elapsed * 1000);
    for (size_t i = 1; i < sizeof keys / sizeof keys[0]; ++i) {
        if (ms > keys[i].ms) continue;
        double t = (ms - keys[i-1].ms) / (keys[i].ms - keys[i-1].ms);
        HsmPanePose a = keys[i-1].pose, b = keys[i].pose;
        return (HsmPanePose){a.alpha + (b.alpha-a.alpha)*t,
                             a.scale + (b.scale-a.scale)*t,
                             a.lift + (b.lift-a.lift)*t};
    }
    return (HsmPanePose){1,1,0};
}

static NSFont *hsmPaneFont(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSURL *url = [NSBundle.mainBundle URLForResource:@"Geist-Regular" withExtension:@"ttf" subdirectory:@"bterm-fonts"];
        if (url && ![NSFont fontWithName:@"Geist-Regular" size:13])
            CTFontManagerRegisterFontsForURL((__bridge CFURLRef)url, kCTFontManagerScopeProcess, NULL);
    });
    NSFont *font = [NSFont fontWithName:@"Geist-Regular" size:13];
    return font ?: [NSFont systemFontOfSize:13];
}

static NSString *hsmMenuKey(NSString *key, NSEventModifierFlags *mods) {
    *mods = 0;
    for (NSString *symbol in @[@"⌘", @"⇧", @"⌥", @"⌃"]) {
        if (![key containsString:symbol]) continue;
        *mods |= [symbol isEqual:@"⌘"] ? NSEventModifierFlagCommand :
                [symbol isEqual:@"⇧"] ? NSEventModifierFlagShift :
                [symbol isEqual:@"⌥"] ? NSEventModifierFlagOption : NSEventModifierFlagControl;
        key = [key stringByReplacingOccurrencesOfString:symbol withString:@""];
    }
    if ([key isEqual:@"↵"] || [key isEqual:@"↩"]) key = @"\r";
    if ([key isEqual:@"↓"]) return [NSString stringWithFormat:@"%C", (unichar)NSDownArrowFunctionKey];
    if ([key isEqual:@"↑"]) return [NSString stringWithFormat:@"%C", (unichar)NSUpArrowFunctionKey];
    return key.lowercaseString;
}

@interface HsmPaneItem : NSButton
@property(nonatomic,copy) NSString *shortcut;
@property(nonatomic,copy) NSArray<NSString *> *children;
@property(nonatomic) BOOL hot, splitRight, splitDown, dark;
@end

@implementation HsmPaneItem
- (BOOL)isFlipped { return YES; }
- (void)setHot:(BOOL)hot {
    if (_hot == hot) return;
    _hot = hot;
    self.needsDisplay = YES;
}
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    NSColor *ink = hsmMenuColor(_dark ? 0xdcd8f0 : 0x23222d, 1);
    NSColor *muted = hsmMenuColor(_dark ? 0xa8a5ba : 0x545160, 1);
    NSColor *icon = hsmMenuColor(_dark ? 0xaeabc0 : 0x555361, 1);
    CGContextSetShouldSmoothFonts(NSGraphicsContext.currentContext.CGContext, false);
    CGFloat w = NSWidth(self.bounds);
    if (_hot) {
        NSRect hit = self.bounds;
        if (_splitRight) hit = NSMakeRect(w - 32, 0, 32, 24);
        [hsmMenuColor(_dark ? 0x33333e : 0xdcdce6, 1) setFill];
        [[NSBezierPath bezierPathWithRoundedRect:hit xRadius:6 yRadius:6] fill];
    }
    if (_splitDown || _splitRight) {
        hsmPaneGlyph(self.title, NSMakeRect(w - 24,4,16,16), muted);
        if (_splitDown) return;
    }
    NSString *label = _splitRight ? @"Split" : self.title;
    if ([label isEqual:@"Record pane"]) label = @"Record";
    hsmPaneGlyph(label, NSMakeRect(_splitRight ? 8.5 : 7,4,16,16), icon);
    NSFont *font = hsmPaneFont();
    NSMutableDictionary *attrs = [@{NSFontAttributeName:font,NSForegroundColorAttributeName:ink} mutableCopy];
    // Zero kern disables the font's own pair adjustment on compact words.
    if (label.length > 6) attrs[NSKernAttributeName] = @(-.04);
    CGFloat y = round((24 - [label sizeWithAttributes:attrs].height) / 2 * 2) / 2;
    CGFloat right = w - 9;
    if (_children.count) {
        hsmPaneGlyph(@"Chevron",NSMakeRect(w - 19.25,4,16,16),hsmMenuColor(_dark ? 0x848294 : 0x656371, 1));
        right -= 20;
    } else if (_shortcut.length && !_splitRight) {
        NSDictionary *keys = @{NSFontAttributeName:font,NSForegroundColorAttributeName:muted};
        NSString *chord = _shortcut;
        // The fallback font substitutes a curved return arrow on some Macs.
        if ([chord hasSuffix:@"↵"] || [chord hasSuffix:@"↩"]) {
            NSBezierPath *arrow = [NSBezierPath bezierPath];
            arrow.lineWidth = 1;
            [arrow moveToPoint:NSMakePoint(right-1,7.5)];
            [arrow lineToPoint:NSMakePoint(right-1,13)];
            [arrow lineToPoint:NSMakePoint(right-7,13)];
            [muted setStroke];
            [arrow stroke];
            [arrow removeAllPoints];
            [arrow moveToPoint:NSMakePoint(right-8,13)];
            [arrow lineToPoint:NSMakePoint(right-5.5,10.7)];
            [arrow lineToPoint:NSMakePoint(right-5.5,15.3)];
            [arrow closePath];
            [muted setFill];
            [arrow fill];
            right -= 9;
            chord = [chord substringToIndex:chord.length-1];
        }
        if ([chord hasPrefix:@"⌃"]) {
            chord = [chord substringFromIndex:1];
            CGFloat x = right - [chord sizeWithAttributes:keys].width - 6;
            NSBezierPath *control = [NSBezierPath bezierPath];
            [control moveToPoint:NSMakePoint(x-4,12)];
            [control lineToPoint:NSMakePoint(x,8)];
            [control lineToPoint:NSMakePoint(x+4,12)];
            [muted setStroke];
            [control stroke];
        }
        CGFloat width = [chord sizeWithAttributes:keys].width;
        [chord drawAtPoint:NSMakePoint(right-width,y) withAttributes:keys];
        right -= width + 16;
    }
    CGFloat left = _splitRight ? 32 : 33;
    NSRect text = NSMakeRect(left,y,MAX(0,right-left-(_splitRight ? 28 : 0)),24);
    NSRectClip(text);
    [label drawAtPoint:text.origin withAttributes:attrs];
}
@end

@interface HsmPaneList : NSView
@property(nonatomic,strong) NSMutableArray<HsmPaneItem *> *items;
@property(nonatomic,strong) NSMutableArray<NSNumber *> *rules;
@property(nonatomic,weak) HsmPaneItem *highlight;
@property(nonatomic) BOOL dark, agent;
@property(nonatomic) NSInteger chosen;
@end

@implementation HsmPaneList
- (BOOL)isFlipped { return YES; }
- (NSInteger)actionForKey:(NSString *)key modifiers:(NSEventModifierFlags)flags {
    flags &= NSEventModifierFlagCommand | NSEventModifierFlagControl | NSEventModifierFlagOption | NSEventModifierFlagShift;
    if (!flags || key.length != 1) return 0;
    for (HsmPaneItem *item in _items) {
        NSEventModifierFlags required;
        NSString *binding = hsmMenuKey(item.shortcut, &required);
        if (required == flags && [binding isEqual:key.lowercaseString]) return item.tag;
    }
    return 0;
}
- (void)pick:(HsmPaneItem *)item { self.chosen = item.tag; }
- (void)setHighlight:(HsmPaneItem *)item {
    _highlight.hot = NO;
    _highlight = item;
    item.hot = YES;
}
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    NSBezierPath *plate = [NSBezierPath bezierPathWithRoundedRect:self.bounds xRadius:13 yRadius:13];
    [plate addClip];
    BOOL solid = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
    // AppKit's menu material lifts the dark base when it composites the plate.
    unsigned base = _dark ? (solid ? 0x1c1a21 : 0x18151c) : 0xf6f6fb;
    [hsmMenuColor(base, solid ? 1 : .94) setFill];
    [plate fill];
    NSGradient *rim = [[NSGradient alloc] initWithStartingColor:[NSColor colorWithWhite:1 alpha:.075]
                                                   endingColor:[NSColor colorWithWhite:1 alpha:0]];
    [rim drawInRect:NSMakeRect(0,0,NSWidth(self.bounds),3) angle:90];
    [hsmMenuColor(_dark ? 0xdcd8f0 : 0x171724, .10) setFill];
    for (NSNumber *y in _rules) NSRectFillUsingOperation(NSMakeRect(14,y.doubleValue,NSWidth(self.bounds)-28,1),NSCompositingOperationSourceOver);
}
- (instancetype)initWithEntries:(NSArray<NSString *> *)rows dark:(BOOL)dark parent:(BOOL)root {
    if (!(self = [super initWithFrame:NSZeroRect])) return nil;
    self.items = [NSMutableArray array];
    self.rules = [NSMutableArray array];
    self.dark = dark;
    self.accessibilityRole = NSAccessibilityMenuRole;
    self.accessibilityLabel = root ? @"Pane menu" : @"Move";
    self.accessibilityElement = YES;
    NSMutableArray<NSString *> *move = [NSMutableArray array];
    for (NSString *row in rows) {
        if ([row hasPrefix:@"Copy link to chat"]) self.agent = YES;
        [move addObject:[row hasPrefix:@"Move\t"] ? [row substringFromIndex:5] : @""];
    }
    CGFloat y = 5, width = root ? (_agent ? 225 : 275.5) : 180;
    BOOL moving = NO;
    NSDictionary *attrs = @{NSFontAttributeName:hsmPaneFont()};
    for (NSUInteger index=0; index<rows.count; index++) {
        NSString *raw = rows[index];
        if (!raw.length) continue;
        if ([raw isEqual:@"-"]) {
            [_rules addObject:@(y+5)];
            y += 11;
            continue;
        }
        NSArray<NSString *> *parts = [raw componentsSeparatedByString:@"\v"];
        HsmPaneItem *item = [[HsmPaneItem alloc] initWithFrame:NSZeroRect];
        item.bordered = NO;
        item.dark = dark;
        item.title = parts.firstObject;
        item.shortcut = parts.count > 1 ? parts.lastObject : @"";
        item.tag = index + 1;
        item.target = self;
        item.action = @selector(pick:);
        if ([raw hasPrefix:@"Move\t"]) {
            if (moving) continue;
            moving = YES;
            item.title = @"Move";
            item.shortcut = @"";
            item.children = move;
            item.tag = -1;
        }
        if (_agent && ([item.title isEqual:@"Record pane"] || [item.title isEqual:@"Stop recording"])) {
            [_rules addObject:@(y+5)];
            y += 11;
        }
        item.splitRight = [item.title isEqual:@"Split right"] && index+1<rows.count && [rows[index+1] hasPrefix:@"Split down"];
        item.splitDown = [item.title isEqual:@"Split down"] && _items.lastObject.splitRight;
        if (item.splitDown) y -= 24;
        item.accessibilityRole = NSAccessibilityMenuItemRole;
        item.accessibilityLabel = item.title;
        item.frame = NSMakeRect(5,y,1,24);
        if (!item.splitRight && !item.splitDown) {
            CGFloat need = [item.title sizeWithAttributes:attrs].width + 58;
            if (item.shortcut.length) need += 16 + [item.shortcut sizeWithAttributes:attrs].width;
            width = MAX(width,MIN(404,ceil(need)));
        }
        [self addSubview:item];
        [_items addObject:item];
        y += 24;
    }
    self.frame = NSMakeRect(0,0,width,y+5);
    for (HsmPaneItem *item in _items) {
        item.frame = NSMakeRect(item.splitDown ? width-40 : 5,NSMinY(item.frame),
            item.splitDown ? 32 : width-10-(item.splitRight ? 35 : 0),24);
    }
    return self;
}
@end

@interface HsmPanePanel : NSPanel
@property(nonatomic,strong) HsmPaneList *list;
@property(nonatomic) NSTimeInterval opened;
@property(nonatomic) BOOL animated, revealing;
@property(nonatomic) NSPoint restingOrigin;
@property(nonatomic,strong) NSView *surface;
@end

@implementation HsmPanePanel
- (instancetype)initWithList:(HsmPaneList *)list owner:(NSWindow *)owner topLeft:(NSPoint)p {
    NSRect screen = NSInsetRect((owner.screen ?: NSScreen.mainScreen).visibleFrame, 5, 5);
    NSSize size = list.frame.size;
    size.height = MIN(size.height, NSHeight(screen));
    NSRect frame = NSMakeRect(MAX(NSMinX(screen),MIN(p.x,NSMaxX(screen)-size.width)),
        MAX(NSMinY(screen),MIN(p.y,NSMaxY(screen))-size.height),size.width,size.height);
    if (!(self = [super initWithContentRect:frame styleMask:NSWindowStyleMaskBorderless |
        NSWindowStyleMaskNonactivatingPanel backing:NSBackingStoreBuffered defer:NO])) return nil;
    self.list = list;
    self.releasedWhenClosed = NO;
    self.animationBehavior = NSWindowAnimationBehaviorNone;
    self.opaque = NO;
    self.backgroundColor = NSColor.clearColor;
    self.hasShadow = YES;
    self.acceptsMouseMovedEvents = YES;
    self.level = NSPopUpMenuWindowLevel;
    self.hidesOnDeactivate = YES;
    if (size.height < NSHeight(list.frame)) {
        NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:self.contentView.bounds];
        scroll.drawsBackground = NO;
        scroll.documentView = list;
        self.contentView = scroll;
    } else if (NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency) {
        self.contentView = list;
    } else {
        NSVisualEffectView *glass = [[NSVisualEffectView alloc] initWithFrame:self.contentView.bounds];
        glass.material = NSVisualEffectMaterialMenu;
        glass.blendingMode = NSVisualEffectBlendingModeBehindWindow;
        glass.state = NSVisualEffectStateActive;
        glass.appearance = [NSAppearance appearanceNamed:list.dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
        glass.maskImage = [NSImage imageWithSize:size flipped:NO drawingHandler:^BOOL(NSRect rect) {
            [NSColor.blackColor setFill];
            [[NSBezierPath bezierPathWithRoundedRect:rect xRadius:13 yRadius:13] fill];
            return YES;
        }];
        [glass addSubview:list];
        self.contentView = glass;
    }
    self.animated = !NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
    self.restingOrigin = frame.origin;
    self.revealing = self.animated;
    if (self.animated) {
        self.surface = self.contentView;
        self.contentView = [[NSView alloc] initWithFrame:self.surface.bounds];
        self.surface.wantsLayer = YES;
        [self.contentView addSubview:self.surface];
        [self step:self.opened];
    }
    [owner addChildWindow:self ordered:NSWindowAbove];
    [self orderFront:nil];
    [self displayIfNeeded];
    self.opened = NSProcessInfo.processInfo.systemUptime;
    return self;
}
- (void)dismiss {
    [self.parentWindow removeChildWindow:self];
    self.ignoresMouseEvents = YES;
    if (!self.animated) { [self orderOut:nil]; return; }
    [NSAnimationContext runAnimationGroup:^(NSAnimationContext *group) {
        group.duration = .10;
        self.animator.alphaValue = 0;
    } completionHandler:^{ [self orderOut:nil]; }];
}
- (void)step:(NSTimeInterval)now {
    if (!_revealing) return;
    HsmPanePose pose = hsmMenuReveal(now - self.opened);
    self.alphaValue = pose.alpha;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    CALayer *layer = self.surface.layer;
    CGPoint anchor = layer.anchorPoint;
    CGAffineTransform transform = CGAffineTransformMakeScale(pose.scale, pose.scale);
    transform.tx = (.5-anchor.x) * NSWidth(self.surface.bounds) * (1-pose.scale);
    transform.ty = (.5-anchor.y) * NSHeight(self.surface.bounds) * (1-pose.scale);
    layer.affineTransform = transform;
    [CATransaction commit];
    // Scale about the panel center while pinning the left edge to the grip.
    NSSize size = self.frame.size;
    CGFloat inset = (1 - pose.scale) * .5;
    [self setFrameOrigin:NSMakePoint(_restingOrigin.x - size.width * inset,
                                     _restingOrigin.y + size.height * inset + pose.lift)];
    if (pose.scale == 1) self.revealing = NO;
}
- (HsmPaneItem *)itemAt:(NSPoint)point {
    NSPoint local = [_list convertPoint:[self convertPointFromScreen:point] fromView:nil];
    for (HsmPaneItem *item in _list.items)
        if (NSPointInRect(local, item.frame)) return item;
    return nil;
}
- (void)selectOffset:(NSInteger)delta {
    NSArray *items = _list.items;
    if (!items.count) return;
    NSInteger n = items.count;
    NSInteger i = _list.highlight ? [items indexOfObjectIdenticalTo:_list.highlight] : (delta < 0 ? 0 : -1);
    _list.highlight = items[(i+delta+n)%n];
    [_list scrollRectToVisible:_list.highlight.frame];
    NSAccessibilityPostNotification(_list.highlight, NSAccessibilityFocusedUIElementChangedNotification);
}
@end

static HsmPanePanel *hsmMovePanel(HsmPanePanel *panel, HsmPaneItem *item) {
    HsmPaneList *list = [[HsmPaneList alloc] initWithEntries:item.children dark:panel.list.dark parent:NO];
    NSRect row = [panel convertRectToScreen:[item convertRect:item.bounds toView:nil]];
    CGFloat x = NSMaxX(panel.frame)-1;
    if (x + NSWidth(list.frame) > NSMaxX(panel.screen.visibleFrame))
        x = NSMinX(panel.frame)-NSWidth(list.frame)+1;
    return [[HsmPanePanel alloc] initWithList:list owner:panel topLeft:NSMakePoint(x,NSMaxY(row)+5)];
}

// Track only this app's events. No global event taps or changes to the
// underlying pane's first responder. Outside presses close without typing.
static uint32_t hsmChoosePaneAction(NSWindow *owner, NSPoint anchor, NSArray<NSString *> *entries, BOOL dark, BOOL grip) {
    HsmPaneList *root = [[HsmPaneList alloc] initWithEntries:entries dark:dark parent:YES];
    if (grip) { anchor.x -= 17; anchor.y -= 9; }
    HsmPanePanel *panel = [[HsmPanePanel alloc] initWithList:root owner:owner topLeft:anchor];
    HsmPanePanel *sub = nil;
    NSTimeInterval hoverAt = 0;
    HsmPaneItem *pressed = nil;
    NSInteger result = 0;
    BOOL activeAtOpen = NSApp.active;
    while (owner.visible && panel.visible && (!activeAtOpen || NSApp.active)) {
        @autoreleasepool {
            NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
            [panel step:now];
            [sub step:now];
            if (root.chosen > 0 || sub.list.chosen > 0) {
                result = MAX(root.chosen,sub.list.chosen);
                break;
            }
            if (!sub && root.highlight.children && hoverAt && now >= hoverAt) root.chosen = -1;
            if (root.chosen == -1) {
                HsmPaneItem *item = root.highlight;
                if (!item.children) for (HsmPaneItem *i in root.items) if (i.children) { item=i; break; }
                root.chosen = 0;
                root.highlight = item;
                if (!sub) sub = hsmMovePanel(panel,item);
                if (!hoverAt) [sub selectOffset:1];
                hoverAt = 0;
            }
            BOOL moving = panel.revealing || sub.revealing;
            NSTimeInterval delay = moving ? 1.0/120 : hoverAt ? .016 : .05;
            NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny
                untilDate:[NSDate dateWithTimeIntervalSinceNow:delay] inMode:NSEventTrackingRunLoopMode dequeue:YES];
            if (!e) continue;
            if (e.type == NSEventTypeKeyDown) {
                HsmPanePanel *active = sub ?: panel;
                HsmPaneItem *item = active.list.highlight;
                NSString *chars = e.charactersIgnoringModifiers;
                unichar key = chars.length ? [chars characterAtIndex:0] : 0;
                result = [active.list actionForKey:chars modifiers:e.modifierFlags];
                if (!result && sub) result = [root actionForKey:chars modifiers:e.modifierFlags];
                if (result) break;
                if (key == NSLeftArrowFunctionKey && item.splitDown) {
                    [active selectOffset:-1];
                } else if (key == 27 || key == NSLeftArrowFunctionKey) {
                    if (!sub) break;
                    [sub dismiss]; sub = nil; hoverAt = 0;
                } else if (key == NSUpArrowFunctionKey || key == NSDownArrowFunctionKey || key == '\t') {
                    hoverAt = 0;
                    [active selectOffset:key == NSUpArrowFunctionKey || (e.modifierFlags & NSEventModifierFlagShift) ? -1 : 1];
                } else if (key == NSRightArrowFunctionKey && item.children) {
                    hoverAt = 0; root.chosen = -1;
                } else if (key == NSRightArrowFunctionKey && item.splitRight) {
                    [active selectOffset:1];
                } else if (key == '\r' || key == ' ' || key == NSEnterCharacter) {
                    if (item) { hoverAt = 0; active.list.chosen = item.tag; }
                } else if (key && !(e.modifierFlags & (NSEventModifierFlagCommand|NSEventModifierFlagControl|NSEventModifierFlagOption))) {
                    for (HsmPaneItem *i in active.list.items)
                        if ([i.title.lowercaseString hasPrefix:chars.lowercaseString]) {
                            active.list.highlight = i; [active.list scrollRectToVisible:i.frame]; break;
                        }
                }
                continue;
            }
            if (e.type == NSEventTypeKeyUp) continue;
            if (e.type == NSEventTypeLeftMouseDown || e.type == NSEventTypeLeftMouseUp ||
                e.type == NSEventTypeRightMouseDown || e.type == NSEventTypeOtherMouseDown ||
                e.type == NSEventTypeMouseMoved || e.type == NSEventTypeLeftMouseDragged) {
                NSPoint p = e.window ? [e.window convertPointToScreen:e.locationInWindow] : e.locationInWindow;
                HsmPanePanel *target = sub && NSPointInRect(p,sub.frame) ? sub : NSPointInRect(p,panel.frame) ? panel : nil;
                BOOL pressedOutside = !target && e.type == NSEventTypeLeftMouseDown;
                if (pressedOutside || e.type == NSEventTypeRightMouseDown || e.type == NSEventTypeOtherMouseDown) break;
                HsmPaneItem *item = [target itemAt:p];
                if (!target && !sub) root.highlight = nil;
                if (target && target.list.highlight != item) {
                    if (target == panel && sub) { [sub dismiss]; sub = nil; }
                    target.list.highlight = item;
                    hoverAt = item.children ? now + .15 : 0;
                }
                if (e.type == NSEventTypeLeftMouseDown) pressed = item;
                if (e.type == NSEventTypeLeftMouseUp) {
                    if (pressed && pressed == item) target.list.chosen = item.tag;
                    pressed = nil;
                }
                continue;
            }
            if (e.type == NSEventTypeScrollWheel && e.window != panel && e.window != sub) break;
            [NSApp sendEvent:e];
        }
    }
    [sub dismiss];
    [panel dismiss];
    return (uint32_t)result;
}
