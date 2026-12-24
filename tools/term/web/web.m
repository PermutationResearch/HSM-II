// Web pages with an address line and a strip of tabs, laid over a window of the
// terminal. Blood decides which tabs there are and where each view goes; this
// shows them and reports what happened.
// Blood's shell passes the mouse and keys on to views that lie above its own.
#import <AppKit/AppKit.h>
#import <CommonCrypto/CommonDigest.h>
#import <WebKit/WebKit.h>

extern uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b);

static const CGFloat BAR = 34;
/// Views from here up are panes, whose tabs Blood keeps. Below, the one beside a window.
static const uint64_t PANES = 1ULL << 40;

/// What is typed as an address. A bare name gets https, this Mac gets http.
/// Anything else is nil: words are not sent to a search engine.
NSURL *hsm_web_address(NSString *typed) {
    NSString *t = [typed stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (t.length == 0 || [t rangeOfCharacterFromSet:NSCharacterSet.whitespaceCharacterSet].location != NSNotFound) return nil;
    if ([t rangeOfString:@"://"].location == NSNotFound) {
        if ([t rangeOfString:@"^[0-9]+(/|$)" options:NSRegularExpressionSearch].location != NSNotFound) t = [@"localhost:" stringByAppendingString:t];
        NSString *host = [NSURLComponents componentsWithString:[@"http://" stringByAppendingString:t]].host.lowercaseString;
        if (host.length == 0) return nil;
        BOOL here = [host isEqual:@"localhost"] || [host hasSuffix:@".localhost"] || [host hasPrefix:@"127."] || [host isEqual:@"::1"] || [host isEqual:@"[::1]"];
        if (!here && [host rangeOfString:@"."].location == NSNotFound) return nil;
        t = [(here ? @"http://" : @"https://") stringByAppendingString:t];
    }
    NSURL *u = [NSURL URLWithString:t];
    return ([@[ @"http", @"https" ] containsObject:u.scheme.lowercaseString] && u.host.length > 0) ? u : nil;
}

// What Blood has not yet read --------------------------------------------------

static NSMutableArray<NSString *> *waiting(void) {
    static NSMutableArray *all;
    if (!all) all = [NSMutableArray new];
    return all;
}

/// A field as one word of a line.
static NSString *flat(NSString *s) {
    s = [s ?: @"" stringByReplacingOccurrencesOfString:@"\\" withString:@"\\\\"];
    s = [s stringByReplacingOccurrencesOfString:@"\t" withString:@"\\t"];
    s = [s stringByReplacingOccurrencesOfString:@"\r" withString:@""];
    return [s stringByReplacingOccurrencesOfString:@"\n" withString:@"\\n"];
}

/// Where downloads go, and which sites may or may not use the camera or microphone.
static NSString *downloads;
static NSMutableDictionary<NSString *, NSNumber *> *grants(void) {
    static NSMutableDictionary *all;
    if (!all) all = [NSMutableDictionary new];
    return all;
}

/// The cookies and logins kept under a name. "private" keeps nothing.
static WKWebsiteDataStore *store_named(NSString *name) {
    if (name.length == 0) return WKWebsiteDataStore.defaultDataStore;
    if ([name isEqual:@"private"]) return WKWebsiteDataStore.nonPersistentDataStore;
    if (@available(macOS 14.0, *)) {
        unsigned char sum[CC_SHA256_DIGEST_LENGTH];
        NSData *d = [name dataUsingEncoding:NSUTF8StringEncoding];
        CC_SHA256(d.bytes, (CC_LONG)d.length, sum);
        return [WKWebsiteDataStore dataStoreForIdentifier:[[NSUUID alloc] initWithUUIDBytes:sum]];
    }
    return WKWebsiteDataStore.nonPersistentDataStore;
}

/// Unpacked WebExtensions, shared by every page made after they are loaded.
static id extensions;

static void load_extension(NSString *path, void (^told)(NSString *)) {
    if (@available(macOS 15.4, *)) {
        if (!extensions) extensions = [WKWebExtensionController new];
        [WKWebExtension extensionWithResourceBaseURL:[NSURL fileURLWithPath:path isDirectory:YES] completionHandler:^(WKWebExtension *e, NSError *err) {
            if (!e) { told(err.localizedDescription); return; }
            WKWebExtensionContext *c = [[WKWebExtensionContext alloc] initForExtension:e];
            // The person named the folder, which is the yes for what it asks.
            for (WKWebExtensionPermission p in e.requestedPermissions) [c setPermissionStatus:WKWebExtensionContextPermissionStatusGrantedExplicitly forPermission:p];
            for (WKWebExtensionMatchPattern *p in e.allRequestedMatchPatterns) [c setPermissionStatus:WKWebExtensionContextPermissionStatusGrantedExplicitly forMatchPattern:p];
            NSError *bad = nil;
            if (![(WKWebExtensionController *)extensions loadExtensionContext:c error:&bad]) { told(bad.localizedDescription); return; }
            told(nil);
        }];
    } else {
        told(@"WebExtensions need macOS 15.4");
    }
}

@interface HsmWeb : NSView <WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate, NSTextFieldDelegate, NSSearchFieldDelegate>
@property(nonatomic) uint64_t view, host, wake;
@property(nonatomic) BOOL left;
/// The tab in sight.
@property(nonatomic, strong) WKWebView *page;
@property(nonatomic, strong) NSMutableDictionary<NSNumber *, WKWebView *> *tabs;
@property(nonatomic, strong) NSNumber *on;
@property(nonatomic, strong) NSString *profile;
@property(nonatomic, strong) NSTextField *line;
@property(nonatomic, strong) NSSearchField *seek;
@property(nonatomic, strong) NSButton *back, *forward;
@property(nonatomic, strong) NSStackView *strip;
@property(nonatomic, strong) NSView *holder;
@property(nonatomic, strong) NSLayoutConstraint *stripHeight;
@property(nonatomic, strong) NSMapTable<WKDownload *, NSString *> *saving;
@end

@implementation HsmWeb

- (instancetype)initWithFrame:(NSRect)frame view:(uint64_t)view {
    self = [super initWithFrame:frame];
    self.view = view;
    self.wantsLayer = YES;
    self.layer.cornerRadius = 10;
    self.layer.masksToBounds = YES;
    _tabs = [NSMutableDictionary new];
    _saving = [NSMapTable strongToStrongObjectsMapTable];
    _back = [self button:@"chevron.left" says:@"Back" does:@selector(goBack)];
    _forward = [self button:@"chevron.right" says:@"Forward" does:@selector(goForward)];
    NSButton *again = [self button:@"arrow.clockwise" says:@"Load Again" does:@selector(again)];
    NSButton *close = [self button:@"xmark" says:@"Close Browser" does:@selector(leave)];
    _line = [NSTextField textFieldWithString:@""];
    _line.placeholderString = @"Address, or a port on this Mac";
    _line.accessibilityLabel = @"Address";
    _line.bezelStyle = NSTextFieldRoundedBezel;
    _line.font = [NSFont systemFontOfSize:12];
    _line.cell.scrollable = YES;
    _line.delegate = self;
    [_line setContentHuggingPriority:1 forOrientation:NSLayoutConstraintOrientationHorizontal];
    _seek = [NSSearchField new];
    _seek.placeholderString = @"Find on page";
    _seek.delegate = self;
    _seek.hidden = YES;
    [_seek.widthAnchor constraintEqualToConstant:140].active = YES;
    NSStackView *bar = [NSStackView stackViewWithViews:@[ _back, _forward, again, _line, _seek, close ]];
    bar.spacing = 6;
    bar.edgeInsets = NSEdgeInsetsMake(0, 10, 0, 10);
    _strip = [NSStackView new];
    _strip.spacing = 2;
    _strip.edgeInsets = NSEdgeInsetsMake(0, 6, 0, 6);
    _holder = [NSView new];
    for (NSView *v in @[ _strip, bar, _holder ]) {
        v.translatesAutoresizingMaskIntoConstraints = NO;
        [self addSubview:v];
        [v.leadingAnchor constraintEqualToAnchor:self.leadingAnchor].active = YES;
        [v.trailingAnchor constraintEqualToAnchor:self.trailingAnchor].active = YES;
    }
    _stripHeight = [_strip.heightAnchor constraintEqualToConstant:0];
    _stripHeight.active = YES;
    [_strip.topAnchor constraintEqualToAnchor:self.topAnchor].active = YES;
    [bar.topAnchor constraintEqualToAnchor:_strip.bottomAnchor].active = YES;
    [bar.heightAnchor constraintEqualToConstant:BAR].active = YES;
    [_holder.topAnchor constraintEqualToAnchor:bar.bottomAnchor].active = YES;
    [_holder.bottomAnchor constraintEqualToAnchor:self.bottomAnchor].active = YES;
    return self;
}

- (NSButton *)button:(NSString *)symbol says:(NSString *)says does:(SEL)what {
    NSButton *b = [NSButton buttonWithImage:[NSImage imageWithSystemSymbolName:symbol accessibilityDescription:says] target:self action:what];
    b.bordered = NO;
    b.toolTip = says;
    return b;
}

- (void)tell:(NSArray<NSString *> *)words {
    NSMutableString *line = [NSMutableString stringWithFormat:@"%llu", _view];
    for (NSString *w in words) [line appendFormat:@"\t%@", flat(w)];
    [waiting() addObject:line];
    blood_ui_post_event(_host, _wake, 0, 0, 0);
}

/// The page of tab `id`, made with the profile and extensions of now.
- (WKWebView *)tab:(NSNumber *)id {
    WKWebView *w = _tabs[id];
    if (w) return w;
    WKWebViewConfiguration *how = [WKWebViewConfiguration new];
    how.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    // "Inspect Element" in the page's menu opens the web inspector.
    [how.preferences setValue:@YES forKey:@"developerExtrasEnabled"];
    how.websiteDataStore = store_named(_profile);
    if (@available(macOS 15.4, *)) { if (extensions) how.webExtensionController = extensions; }
    w = [[WKWebView alloc] initWithFrame:_holder.bounds configuration:how];
    w.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    w.navigationDelegate = self;
    w.UIDelegate = self;
    w.allowsBackForwardNavigationGestures = YES;
    if (@available(macOS 13.3, *)) w.inspectable = YES;
    w.hidden = YES;
    [_holder addSubview:w];
    _tabs[id] = w;
    return w;
}

- (void)select:(NSNumber *)id {
    WKWebView *w = [self tab:id];
    if (_page != w) {
        _page.hidden = YES;
        _page = w;
        w.hidden = NO;
    }
    _on = id;
    _line.stringValue = [w.URL.scheme hasPrefix:@"http"] ? w.URL.absoluteString : @"";
    [self settle];
}

- (void)close:(NSNumber *)id {
    WKWebView *w = _tabs[id];
    [w removeFromSuperview];
    [_tabs removeObjectForKey:id];
    if (w == _page) _page = nil;
}

/// The strip of tabs: each a title to choose and a cross to close, then a plus.
- (void)strip:(NSArray<NSString *> *)titles selected:(NSInteger)selected ids:(NSArray<NSNumber *> *)ids {
    for (NSView *v in [_strip.arrangedSubviews copy]) [v removeFromSuperview];
    for (NSUInteger i = 0; i < titles.count; i++) {
        NSString *t = titles[i].length > 24 ? [[titles[i] substringToIndex:23] stringByAppendingString:@"…"] : titles[i];
        NSButton *b = [NSButton buttonWithTitle:t target:self action:@selector(pick:)];
        [b setButtonType:NSButtonTypePushOnPushOff];
        b.bezelStyle = NSBezelStyleAccessoryBarAction;
        b.tag = ids[i].integerValue;
        b.state = (NSInteger)i == selected ? NSControlStateValueOn : NSControlStateValueOff;
        NSButton *x = [self button:@"xmark" says:@"Close Tab" does:@selector(drop:)];
        x.tag = ids[i].integerValue;
        [_strip addArrangedSubview:b];
        [_strip addArrangedSubview:x];
    }
    if (titles.count) [_strip addArrangedSubview:[self button:@"plus" says:@"New Tab" does:@selector(more)]];
    _stripHeight.constant = titles.count ? 26 : 0;
}

- (void)pick:(NSButton *)b { [self tell:@[ @"want", @"select", [@(b.tag) stringValue] ]]; }
- (void)drop:(NSButton *)b { [self tell:@[ @"want", @"close", [@(b.tag) stringValue] ]]; }
- (void)more { [self tell:@[ @"want", @"new", @"0" ]]; }

- (void)goBack { [_page goBack]; }
- (void)goForward { [_page goForward]; }
- (void)again { if (_page.URL) [_page reload]; else [self go]; }

/// Gives the keyboard back to the terminal and asks to be put away.
- (void)leave {
    [self release_keys];
    if (_view >= PANES) { [self tell:@[ @"closed" ]]; return; }
    _left = YES;
    blood_ui_post_event(_host, _wake, 0, 0, 0);
}

- (void)release_keys {
    for (NSView *v in self.superview.subviews) {
        if ([v isKindOfClass:HsmWeb.class]) continue;
        if (v.acceptsFirstResponder && [self.window makeFirstResponder:v]) return;
    }
}

- (void)settle {
    _back.enabled = _page.canGoBack;
    _forward.enabled = _page.canGoForward;
}

- (void)load:(NSString *)typed {
    NSURL *u = hsm_web_address(typed);
    if (!u) { [self say:[NSString stringWithFormat:@"“%@” is not an address.", typed]]; return; }
    _line.stringValue = u.absoluteString;
    [_page loadRequest:[NSURLRequest requestWithURL:u]];
}

- (void)go {
    [self load:_line.stringValue];
    [self.window makeFirstResponder:_page];
}

/// Shows a message of ours in place of a page.
- (void)say:(NSString *)what {
    NSString *t = what;
    for (NSArray *p in @[ @[ @"&", @"&amp;" ], @[ @"<", @"&lt;" ], @[ @">", @"&gt;" ] ]) t = [t stringByReplacingOccurrencesOfString:p[0] withString:p[1]];
    [_page loadHTMLString:[NSString stringWithFormat:@"<meta name=color-scheme content='light dark'><title>Not shown</title><p style='font:13px -apple-system;margin:24px'>%@</p>", t] baseURL:nil];
}

- (void)find:(NSString *)what backwards:(BOOL)back {
    WKFindConfiguration *c = [WKFindConfiguration new];
    c.backwards = back;
    c.wraps = YES;
    [_page findString:what withConfiguration:c completionHandler:^(WKFindResult *r) { [self tell:@[ @"found", r.matchFound ? @"1" : @"0" ]]; }];
}

- (BOOL)control:(NSControl *)c textView:(NSTextView *)t doCommandBySelector:(SEL)what {
    (void)t;
    if (c == _seek) {
        if (what == @selector(insertNewline:)) { [self find:_seek.stringValue backwards:(NSApp.currentEvent.modifierFlags & NSEventModifierFlagShift) != 0]; return YES; }
        if (what == @selector(cancelOperation:)) { _seek.hidden = YES; [self.window makeFirstResponder:_page]; return YES; }
        return NO;
    }
    if (what == @selector(insertNewline:)) { [self go]; return YES; }
    if (what == @selector(cancelOperation:)) { [self release_keys]; return YES; }
    return NO;
}

/// The keys of a browser, while it has the keyboard.
- (BOOL)performKeyEquivalent:(NSEvent *)e {
    NSResponder *r = self.window.firstResponder;
    BOOL mine = [r isKindOfClass:NSView.class] && [(NSView *)r isDescendantOf:self];
    if (mine && (e.modifierFlags & NSEventModifierFlagDeviceIndependentFlagsMask & ~NSEventModifierFlagCapsLock) == NSEventModifierFlagCommand) {
        NSString *k = e.charactersIgnoringModifiers;
        if ([k isEqual:@"l"]) { [self.window makeFirstResponder:_line]; return YES; }
        if ([k isEqual:@"f"]) { _seek.hidden = NO; [self.window makeFirstResponder:_seek]; return YES; }
        if ([k isEqual:@"t"] && _view >= PANES) { [self more]; return YES; }
        if ([k isEqual:@"r"]) { [self again]; return YES; }
        if ([k isEqual:@"["]) { [self goBack]; return YES; }
        if ([k isEqual:@"]"]) { [self goForward]; return YES; }
        if ([k isEqual:@"w"]) {
            if (_view >= PANES && _tabs.count > 1) [self tell:@[ @"want", @"close", _on.stringValue ]];
            else [self leave];
            return YES;
        }
    }
    return [super performKeyEquivalent:e];
}

// What a page may do ----------------------------------------------------------

/// Only web pages: a page cannot open files or start other apps.
- (void)webView:(WKWebView *)w decidePolicyForNavigationAction:(WKNavigationAction *)a decisionHandler:(void (^)(WKNavigationActionPolicy))answer {
    (void)w;
    NSString *s = a.request.URL.scheme.lowercaseString ?: @"";
    BOOL ok = [@[ @"http", @"https", @"about", @"blob", @"data", @"webkit-extension" ] containsObject:s];
    answer(!ok ? WKNavigationActionPolicyCancel : a.shouldPerformDownload ? WKNavigationActionPolicyDownload : WKNavigationActionPolicyAllow);
}

- (void)webView:(WKWebView *)w decidePolicyForNavigationResponse:(WKNavigationResponse *)r decisionHandler:(void (^)(WKNavigationResponsePolicy))answer {
    (void)w;
    BOOL attached = [r.response isKindOfClass:NSHTTPURLResponse.class] &&
        [[(NSHTTPURLResponse *)r.response valueForHTTPHeaderField:@"Content-Disposition"].lowercaseString hasPrefix:@"attachment"];
    answer(r.canShowMIMEType && !attached ? WKNavigationResponsePolicyAllow : WKNavigationResponsePolicyDownload);
}

- (void)webView:(WKWebView *)w navigationAction:(WKNavigationAction *)a didBecomeDownload:(WKDownload *)d { (void)w; (void)a; d.delegate = self; }
- (void)webView:(WKWebView *)w navigationResponse:(WKNavigationResponse *)r didBecomeDownload:(WKDownload *)d { (void)w; (void)r; d.delegate = self; }

/// Into the downloads folder, under a name that takes nothing already there.
- (void)download:(WKDownload *)d decideDestinationUsingResponse:(NSURLResponse *)r suggestedFilename:(NSString *)name completionHandler:(void (^)(NSURL *))answer {
    (void)r;
    NSString *dir = downloads ?: [NSHomeDirectory() stringByAppendingPathComponent:@"Downloads"];
    [NSFileManager.defaultManager createDirectoryAtPath:dir withIntermediateDirectories:YES attributes:nil error:nil];
    NSString *base = name.lastPathComponent.length ? name.lastPathComponent : @"download";
    if ([base hasPrefix:@"."]) base = [@"download" stringByAppendingString:base];
    NSString *to = [dir stringByAppendingPathComponent:base];
    for (int i = 2; [NSFileManager.defaultManager fileExistsAtPath:to]; i++) {
        NSString *stem = base.stringByDeletingPathExtension;
        NSString *named = [NSString stringWithFormat:@"%@ %d", stem, i];
        if (base.pathExtension.length) named = [named stringByAppendingPathExtension:base.pathExtension];
        to = [dir stringByAppendingPathComponent:named];
    }
    [_saving setObject:to forKey:d];
    answer([NSURL fileURLWithPath:to]);
}

- (void)downloadDidFinish:(WKDownload *)d {
    [self tell:@[ @"download", [_saving objectForKey:d] ?: @"", @"done" ]];
    [_saving removeObjectForKey:d];
}

- (void)download:(WKDownload *)d didFailWithError:(NSError *)e resumeData:(NSData *)data {
    (void)data;
    [self tell:@[ @"download", [_saving objectForKey:d] ?: @"", e.localizedDescription ]];
    [_saving removeObjectForKey:d];
}

/// Choosing a file to send to a page.
- (void)webView:(WKWebView *)w runOpenPanelWithParameters:(WKOpenPanelParameters *)p initiatedByFrame:(WKFrameInfo *)f completionHandler:(void (^)(NSArray<NSURL *> *))answer {
    (void)w; (void)f;
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.allowsMultipleSelection = p.allowsMultipleSelection;
    panel.canChooseDirectories = p.allowsDirectories;
    answer([panel runModal] == NSModalResponseOK ? panel.URLs : nil);
}

/// A link for a new window: a new tab in a pane, the same page beside a window.
- (WKWebView *)webView:(WKWebView *)w createWebViewWithConfiguration:(WKWebViewConfiguration *)c forNavigationAction:(WKNavigationAction *)a windowFeatures:(WKWindowFeatures *)f {
    (void)c; (void)f;
    if (!a.targetFrame) {
        if (_view >= PANES) [self tell:@[ @"newtab", a.request.URL.absoluteString ?: @"" ]];
        else [w loadRequest:a.request];
    }
    return nil;
}

/// What was settled with `browser allow` and `deny`; else WebKit asks the person.
- (void)webView:(WKWebView *)w requestMediaCapturePermissionForOrigin:(WKSecurityOrigin *)o initiatedByFrame:(WKFrameInfo *)f type:(WKMediaCaptureType)t decisionHandler:(void (^)(WKPermissionDecision))answer {
    (void)w; (void)f;
    NSString *origin = [NSString stringWithFormat:@"%@://%@:%ld", o.protocol, o.host, (long)o.port];
    NSString *kind = t == WKMediaCaptureTypeCamera ? @"camera" : t == WKMediaCaptureTypeMicrophone ? @"microphone" : @"camera+microphone";
    NSNumber *said = grants()[[NSString stringWithFormat:@"%@ %@", origin, kind]];
    [self tell:@[ @"permission", origin, kind, !said ? @"ask" : said.boolValue ? @"allow" : @"deny" ]];
    answer(!said ? WKPermissionDecisionPrompt : said.boolValue ? WKPermissionDecisionGrant : WKPermissionDecisionDeny);
}

- (void)report:(WKWebView *)w {
    for (NSNumber *id in _tabs) {
        if (_tabs[id] != w) continue;
        [self tell:@[ @"title", id.stringValue, w.URL.absoluteString ?: @"", w.title ?: @"" ]];
    }
}

- (void)webView:(WKWebView *)w didCommitNavigation:(WKNavigation *)n {
    (void)n;
    // Not while the person types there, and not for our own messages.
    if (w == _page && !_line.currentEditor && [w.URL.scheme hasPrefix:@"http"]) _line.stringValue = w.URL.absoluteString;
    [self settle];
}

- (void)webView:(WKWebView *)w didFinishNavigation:(WKNavigation *)n { (void)n; [self settle]; [self report:w]; }

- (void)webView:(WKWebView *)w didFailProvisionalNavigation:(WKNavigation *)n withError:(NSError *)e {
    (void)n;
    // Given up for another page, or turned into a download above.
    if (e.code == NSURLErrorCancelled || [e.domain isEqual:@"WebKitErrorDomain"]) return;
    if (w == _page) [self say:e.localizedDescription];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)w { if (w == _page) [self say:@"This page has stopped. Load it again."]; }

// What Blood asks ----------------------------------------------------------------

- (void)result:(NSString *)req ok:(BOOL)ok text:(NSString *)text { [self tell:@[ @"result", req, ok ? @"ok" : @"err", text ?: @"" ]]; }

- (void)eval:(NSString *)script request:(NSString *)req {
    if (!_page) { [self result:req ok:NO text:@"there is no page"]; return; }
    [_page evaluateJavaScript:script completionHandler:^(id r, NSError *e) {
        if (e) [self result:req ok:NO text:e.userInfo[@"WKJavaScriptExceptionMessage"] ?: e.localizedDescription];
        else [self result:req ok:YES text:r && r != NSNull.null ? [NSString stringWithFormat:@"%@", r] : @""];
    }];
}

- (void)capture:(NSString *)path request:(NSString *)req {
    if (!_page) { [self result:req ok:NO text:@"there is no page"]; return; }
    [_page takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *image, NSError *e) {
        CGImageRef cg = [image CGImageForProposedRect:NULL context:nil hints:nil];
        if (!cg) { [self result:req ok:NO text:e.localizedDescription ?: @"no picture"]; return; }
        NSData *png = [[[NSBitmapImageRep alloc] initWithCGImage:cg] representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        BOOL wrote = [png writeToFile:path atomically:YES];
        [self result:req ok:wrote text:wrote ? path : @"the picture could not be written"];
    }];
}

@end

// For Blood -------------------------------------------------------------------

/// The views on screen, by number. A window that is gone takes its views along.
static NSMapTable<NSNumber *, HsmWeb *> *pages(void) {
    static NSMapTable *all;
    if (!all) all = [NSMapTable strongToWeakObjectsMapTable];
    return all;
}

/// Views told things before they have a place wait here.
static NSMutableDictionary<NSNumber *, HsmWeb *> *unplaced(void) {
    static NSMutableDictionary *all;
    if (!all) all = [NSMutableDictionary new];
    return all;
}

static HsmWeb *view_numbered(uint64_t view) {
    HsmWeb *p = [pages() objectForKey:@(view)] ?: unplaced()[@(view)];
    if (p) return p;
    p = [[HsmWeb alloc] initWithFrame:NSMakeRect(0, 0, 400, 400) view:view];
    unplaced()[@(view)] = p;
    return p;
}

void hsm_web_place(uint64_t view, uint64_t host, uint64_t wake, double x, double y, double w, double h, uint32_t shown, uint32_t dark) {
    HsmWeb *p = [pages() objectForKey:@(view)];
    if (!shown) {
        if (!p || p.hidden) return;
        NSResponder *r = p.window.firstResponder;
        if ([r isKindOfClass:NSView.class] && [(NSView *)r isDescendantOf:p]) [p release_keys];
        p.hidden = YES;
        return;
    }
    BOOL fresh = !p;
    if (fresh) {
        // Not every window is key when a program asks, as when nobody has clicked it.
        NSWindow *win = NSApp.keyWindow ?: NSApp.mainWindow ?: NSApp.orderedWindows.firstObject;
        if (!win.contentView) return;
        p = view_numbered(view);
        [win.contentView addSubview:p];
        [pages() setObject:p forKey:@(view)];
        [unplaced() removeObjectForKey:@(view)];
    }
    p.host = host;
    p.wake = wake;
    // The one beside a window has a single tab of its own.
    if (view < PANES && !p.page) [p select:@1];
    NSView *root = p.superview;
    NSRect at = NSMakeRect(x, root.isFlipped ? y : root.bounds.size.height - y - h, w, h);
    if (!NSEqualRects(p.frame, at)) p.frame = at;
    NSAppearanceName look = dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua;
    if (![p.appearance.name isEqual:look]) {
        p.appearance = [NSAppearance appearanceNamed:look];
        p.layer.backgroundColor = [NSColor colorWithWhite:dark ? 0.13 : 0.96 alpha:1].CGColor;
    }
    if (fresh || p.hidden) {
        p.hidden = NO;
        // A pane's view takes the keys only when clicked: the terminal has them.
        if (view < PANES) [p.window makeFirstResponder:p.page.URL ? p.page : p.line];
    }
}

/// One thing to do: words with a tab between each, escaped as `flat` does.
void hsm_web_do(uint64_t view, const char *bytes, uint64_t len) {
    NSString *line = [[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
    NSMutableArray<NSString *> *w = [NSMutableArray new];
    for (NSString *part in [line componentsSeparatedByString:@"\t"]) {
        NSMutableString *s = [NSMutableString new];
        for (NSUInteger i = 0; i < part.length; i++) {
            unichar c = [part characterAtIndex:i];
            if (c == '\\' && i + 1 < part.length) {
                unichar n = [part characterAtIndex:++i];
                c = n == 'n' ? '\n' : n == 't' ? '\t' : n;
            }
            [s appendFormat:@"%C", c];
        }
        [w addObject:s];
    }
    NSString *verb = w.firstObject;
    while (w.count < 3) [w addObject:@""];
    if ([verb isEqual:@"downloads"]) { downloads = w[1]; return; }
    if ([verb isEqual:@"allow"] || [verb isEqual:@"deny"]) {
        grants()[[NSString stringWithFormat:@"%@ %@", w[1], w[2]]] = @([verb isEqual:@"allow"]);
        return;
    }
    if ([verb isEqual:@"gone"]) {
        HsmWeb *p = [pages() objectForKey:@(view)];
        [p release_keys];
        [p removeFromSuperview];
        [pages() removeObjectForKey:@(view)];
        [unplaced() removeObjectForKey:@(view)];
        return;
    }
    HsmWeb *p = view_numbered(view);
    if ([verb isEqual:@"ext"]) {
        NSString *req = w[1];
        load_extension(w[2], ^(NSString *bad) { [p result:req ok:!bad text:bad ?: @"loaded"]; });
    } else if ([verb isEqual:@"profile"]) {
        p.profile = w[1];
    } else if ([verb isEqual:@"tab"]) {
        [p select:@(w[1].longLongValue)];
        if (w[2].length) [p load:w[2]];
    } else if ([verb isEqual:@"show"]) {
        [p select:@(w[1].longLongValue)];
    } else if ([verb isEqual:@"drop"]) {
        [p close:@(w[1].longLongValue)];
    } else if ([verb isEqual:@"strip"]) {
        NSMutableArray<NSString *> *titles = [NSMutableArray new];
        NSMutableArray<NSNumber *> *ids = [NSMutableArray new];
        for (NSUInteger i = 2; i + 1 < w.count; i += 2) { [ids addObject:@(w[i].longLongValue)]; [titles addObject:w[i + 1]]; }
        [p strip:titles selected:w[1].integerValue ids:ids];
    } else if ([verb isEqual:@"back"]) {
        [p goBack];
    } else if ([verb isEqual:@"forward"]) {
        [p goForward];
    } else if ([verb isEqual:@"reload"]) {
        [p again];
    } else if ([verb isEqual:@"find"]) {
        [p find:w[1] backwards:NO];
    } else if ([verb isEqual:@"eval"]) {
        [p eval:w[2] request:w[1]];
    } else if ([verb isEqual:@"shot"]) {
        [p capture:w[2] request:w[1]];
    }
}

/// The next thing that happened, or nothing: its length, cut to `room`.
uint64_t hsm_web_take(char *into, uint64_t room) {
    NSString *line = waiting().firstObject;
    if (!line) return 0;
    [waiting() removeObjectAtIndex:0];
    NSData *d = [line dataUsingEncoding:NSUTF8StringEncoding];
    uint64_t n = d.length < room ? d.length : room;
    memcpy(into, d.bytes, n);
    return n;
}

uint32_t hsm_web_left(uint64_t view) {
    HsmWeb *p = [pages() objectForKey:@(view)];
    BOOL left = p.left;
    p.left = NO;
    return left;
}
