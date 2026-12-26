// Runs web.m in a window that is never shown. See web.test.mjs, which builds and starts it.
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

NSURL *hsm_web_address(NSString *typed);
uint32_t hsm_drop_watch(uint64_t host, uint64_t wake);
uint64_t hsm_drop_take(uint64_t host, char *into, uint64_t room);
void hsm_web_place(uint64_t view, uint64_t host, uint64_t wake, double x, double y, double w, double h, uint32_t shown, uint32_t dark);
uint32_t hsm_web_left(uint64_t host);
uint64_t hsm_web_take(char *into, uint64_t room);
uint64_t hsm_web_state(char *into, uint64_t room);
void hsm_web_do(uint64_t view, const char *bytes, uint64_t len);

static uint64_t woken;
uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b) {
    (void)mods; (void)a; (void)b;
    woken = host * 100 + kind;
    return 1;
}

static NSWindow *only;
@interface App : NSApplication
@end
@implementation App
- (NSWindow *)keyWindow { return only; }
@end
@interface Terminal : NSView
@end
@implementation Terminal
- (BOOL)acceptsFirstResponder { return YES; }
@end

@interface NSView (Browser)
@property(readonly) WKWebView *page;
@property(readonly) NSTextField *line;
- (void)go;
- (BOOL)control:(NSControl *)c textView:(NSTextView *)t doCommandBySelector:(SEL)what;
@end

/// A drag as AppKit would hand it over.
@interface Drag : NSObject
@property NSPasteboard *draggingPasteboard;
@property NSPoint draggingLocation;
@end
@implementation Drag
@end

static int bad;
#define CHECK(x) do { if (!(x)) { bad++; printf("line %d: %s\n", __LINE__, #x); } } while (0)

static BOOL until(BOOL (^met)(void)) {
    NSDate *end = [NSDate dateWithTimeIntervalSinceNow:20];
    while (!met() && end.timeIntervalSinceNow > 0) [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    return met();
}

static void tell(NSString *line) {
    NSData *d = [line dataUsingEncoding:NSUTF8StringEncoding];
    hsm_web_do(0, d.bytes, d.length);
}

static NSString *holds(void) {
    char out[512];
    uint64_t n = hsm_web_state(out, sizeof out);
    return [[NSString alloc] initWithBytes:out length:n encoding:NSUTF8StringEncoding];
}

/// Hands an event to whoever asked for its kind, as the system would.
static void hand(AEEventClass kind, AEEventID id, NSAppleEventDescriptor *what) {
    NSAppleEventDescriptor *e = [NSAppleEventDescriptor appleEventWithEventClass:kind eventID:id targetDescriptor:[NSAppleEventDescriptor currentProcessDescriptor] returnID:kAutoGenerateReturnID transactionID:kAnyTransactionID];
    [e setParamDescriptor:what forKeyword:keyDirectObject];
    AppleEvent reply = {typeNull, NULL};
    [NSAppleEventManager.sharedAppleEventManager dispatchRawAppleEvent:e.aeDesc withRawReply:&reply handlerRefCon:(void *)&bad];
}

static NSString *taken(void) {
    char out[4096];
    uint64_t n = hsm_web_take(out, sizeof out);
    return [[NSString alloc] initWithBytes:out length:n encoding:NSUTF8StringEncoding];
}

static NSString *typed(NSString *t) { return hsm_web_address(t).absoluteString; }

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 2) return 2;
        NSString *port = @(argv[1]);
        [App sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];

        CHECK([typed(@"3000") isEqual:@"http://localhost:3000"]);
        CHECK([typed(@"3000/a") isEqual:@"http://localhost:3000/a"]);
        CHECK([typed(@" localhost:3000/a?b ") isEqual:@"http://localhost:3000/a?b"]);
        CHECK([typed(@"127.0.0.1:80") isEqual:@"http://127.0.0.1:80"]);
        CHECK([typed(@"example.com/x") isEqual:@"https://example.com/x"]);
        CHECK([typed(@"localhost.example.com") isEqual:@"https://localhost.example.com"]);
        CHECK([typed(@"http://example.com") isEqual:@"http://example.com"]);
        for (NSString *no in @[ @"", @"two words", @"word", @"file:///etc/passwd", @"javascript://x/%0aalert(1)", @"javascript:alert(1)", @"ssh://a.b" ]) CHECK(!hsm_web_address(no));

        // What the system asks the app to open.
        [NSNotificationCenter.defaultCenter postNotificationName:NSApplicationWillFinishLaunchingNotification object:NSApp];
        hand(kCoreEventClass, kAEOpenDocuments, [NSAppleEventDescriptor descriptorWithFileURL:[NSURL fileURLWithPath:@"/tmp"]]);
        CHECK([taken() isEqual:@"0\topen\t/tmp"]);
        hand(kInternetEventClass, kAEGetURL, [NSAppleEventDescriptor descriptorWithString:@"bterm://open?path=/tmp/a%20b"]);
        CHECK([taken() isEqual:@"0\topen\t/tmp/a b"]);
        hand(kInternetEventClass, kAEGetURL, [NSAppleEventDescriptor descriptorWithString:@"bterm://run?path=/bin/sh"]);
        CHECK([taken() isEqual:@""]);

        // Secure keyboard entry is only asked for while this app is not in front.
        tell(@"secure\t1");
        CHECK([holds() hasPrefix:@"secure wanted\n"]);
        tell(@"secure\t0");
        tell(@"status\t❯ 2 working");
        CHECK([holds() isEqual:@"secure off\nmenu bar ❯ 2 working\n"]);
        tell(@"status\t");
        CHECK([holds() isEqual:@"secure off\nmenu bar -\n"]);

        only = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 800, 600) styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:YES];
        Terminal *term = [[Terminal alloc] initWithFrame:only.contentView.bounds];
        [only.contentView addSubview:term];
        [only makeFirstResponder:term];

        hsm_web_place(7, 7, 5, 400, 40, 390, 550, 0, 1);
        CHECK(only.contentView.subviews.count == 1);
        hsm_web_place(7, 7, 5, 400, 40, 390, 550, 1, 1);
        NSView *web = only.contentView.subviews.lastObject;
        CHECK(web != term && NSEqualRects(web.frame, NSMakeRect(400, 10, 390, 550)));
        CHECK(web.line.currentEditor != nil);

        web.line.stringValue = port;
        CHECK([web control:web.line textView:(NSTextView *)web.line.currentEditor doCommandBySelector:@selector(insertNewline:)]);
        CHECK(until(^{ return [web.page.title isEqual:@"First"]; }));
        CHECK([web.line.stringValue hasSuffix:[port stringByAppendingString:@"/"]]);

        // A page cannot leave the web or take a file.
        __block int asked = 0;
        for (NSString *js in @[ @"location.href='file:///etc/hosts'", @"location.href='ssh://nowhere.invalid'" ])
            [web.page evaluateJavaScript:js completionHandler:^(id r, NSError *e) { (void)r; (void)e; asked++; }];
        CHECK(until(^{ return (BOOL)(asked == 2); }));
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.5]];
        CHECK([web.page.title isEqual:@"First"]);
        // A link meant for a new window opens here.
        web.line.stringValue = [port stringByAppendingString:@"/"];
        [web go];
        // The old page has that title already: wait for the new load to end, or
        // it arrives after the click and takes the second page's place.
        CHECK(until(^{ return (BOOL)(!web.page.isLoading && [web.page.title isEqual:@"First"]); }));
        [web.page evaluateJavaScript:@"document.querySelector('a').click()" completionHandler:nil];
        CHECK(until(^{ return [web.page.title isEqual:@"Second"]; }));
        CHECK([web.line.stringValue hasSuffix:@"/second"] && web.page.canGoBack);

        web.line.stringValue = @"<b>no words</b>";
        [web go];
        __block NSString *text;
        CHECK(until(^{ [web.page evaluateJavaScript:@"document.body.innerText" completionHandler:^(id r, NSError *e) { (void)e; text = r; }]; return [text containsString:@"“<b>no words</b>” is not an address"]; }));

        // Hidden, it gives the keys back; shown again, the page is still there.
        [only makeFirstResponder:web.page];
        hsm_web_place(7, 7, 5, 400, 40, 390, 550, 0, 1);
        CHECK(web.hidden && only.firstResponder == term);
        hsm_web_place(7, 7, 5, 300, 40, 490, 550, 1, 0);
        CHECK(!web.hidden && web.frame.origin.x == 300 && only.contentView.subviews.count == 2);

        CHECK(!hsm_web_left(7));
        NSEvent *w = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:NSEventModifierFlagCommand timestamp:0 windowNumber:0 context:nil characters:@"w" charactersIgnoringModifiers:@"w" isARepeat:NO keyCode:13];
        CHECK([web performKeyEquivalent:w] && woken == 705 && only.firstResponder == term);
        CHECK(hsm_web_left(7) && !hsm_web_left(7) && !hsm_web_left(8));
        CHECK(![web performKeyEquivalent:w]);

        // Files dropped on the window come with their place, counted from the top.
        CHECK(hsm_drop_watch(7, 9) == 1 && hsm_drop_watch(7, 9) == 1 && hsm_drop_watch(8, 9) == 0);
        NSView *over = only.contentView.subviews.lastObject;
        CHECK([over hitTest:NSMakePoint(10, 10)] == nil);
        Drag *drag = [Drag new];
        drag.draggingPasteboard = [NSPasteboard pasteboardWithUniqueName];
        drag.draggingLocation = NSMakePoint(30, over.bounds.size.height - 40);
        [drag.draggingPasteboard writeObjects:@[ @"plain words" ]];
        id<NSDraggingDestination> into = (id<NSDraggingDestination>)over;
        CHECK([into draggingEntered:(id)drag] == NSDragOperationNone);
        [drag.draggingPasteboard clearContents];
        [drag.draggingPasteboard writeObjects:@[ [NSURL fileURLWithPath:@"/tmp/a b"], [NSURL fileURLWithPath:@"/tmp/c"] ]];
        CHECK([into draggingEntered:(id)drag] == NSDragOperationCopy && [into performDragOperation:(id)drag] && woken == 709);
        char got[256];
        uint64_t n = hsm_drop_take(7, got, sizeof got);
        CHECK(n == 21 && memcmp(got, "30 40\0/tmp/a b\0/tmp/c", 21) == 0 && hsm_drop_take(7, got, sizeof got) == 0);
        [drag.draggingPasteboard releaseGlobally];
    }
    printf(bad ? "%d failed\n" : "all passed\n", bad);
    return bad != 0;
}
