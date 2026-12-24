// A web page with an address line, laid over a window of the terminal.
// Blood's shell passes the mouse and keys on to views that lie above its own.
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

extern uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b);

static const CGFloat BAR = 34;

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

@interface HsmWeb : NSView <WKNavigationDelegate, WKUIDelegate, NSTextFieldDelegate>
@property(nonatomic) uint64_t host, wake;
@property(nonatomic) BOOL left;
@property(nonatomic, strong) WKWebView *page;
@property(nonatomic, strong) NSTextField *line;
@property(nonatomic, strong) NSButton *back, *forward;
@end

@implementation HsmWeb

- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    self.wantsLayer = YES;
    self.layer.cornerRadius = 10;
    self.layer.masksToBounds = YES;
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
    NSStackView *bar = [NSStackView stackViewWithViews:@[ _back, _forward, again, _line, close ]];
    bar.spacing = 6;
    bar.edgeInsets = NSEdgeInsetsMake(0, 10, 0, 10);
    WKWebViewConfiguration *how = [WKWebViewConfiguration new];
    how.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    _page = [[WKWebView alloc] initWithFrame:NSZeroRect configuration:how];
    _page.navigationDelegate = self;
    _page.UIDelegate = self;
    _page.allowsBackForwardNavigationGestures = YES;
    if (@available(macOS 13.3, *)) _page.inspectable = YES;
    for (NSView *v in @[ bar, _page ]) {
        v.translatesAutoresizingMaskIntoConstraints = NO;
        [self addSubview:v];
        [v.leadingAnchor constraintEqualToAnchor:self.leadingAnchor].active = YES;
        [v.trailingAnchor constraintEqualToAnchor:self.trailingAnchor].active = YES;
    }
    [bar.topAnchor constraintEqualToAnchor:self.topAnchor].active = YES;
    [bar.heightAnchor constraintEqualToConstant:BAR].active = YES;
    [_page.topAnchor constraintEqualToAnchor:bar.bottomAnchor].active = YES;
    [_page.bottomAnchor constraintEqualToAnchor:self.bottomAnchor].active = YES;
    [self settle];
    return self;
}

- (NSButton *)button:(NSString *)symbol says:(NSString *)says does:(SEL)what {
    NSButton *b = [NSButton buttonWithImage:[NSImage imageWithSystemSymbolName:symbol accessibilityDescription:says] target:self action:what];
    b.bordered = NO;
    b.toolTip = says;
    return b;
}

- (void)goBack { [_page goBack]; }
- (void)goForward { [_page goForward]; }
- (void)again { if (_page.URL) [_page reload]; else [self go]; }

/// Gives the keyboard back to the terminal and asks to be put away.
- (void)leave {
    [self release_keys];
    _left = YES;
    blood_ui_post_event(_host, _wake, 0, 0, 0);
}

- (void)release_keys {
    for (NSView *v in self.superview.subviews) {
        if (v == self) break;
        if (v.acceptsFirstResponder && [self.window makeFirstResponder:v]) return;
    }
}

- (void)settle {
    _back.enabled = _page.canGoBack;
    _forward.enabled = _page.canGoForward;
}

- (void)go {
    NSURL *u = hsm_web_address(_line.stringValue);
    if (!u) { [self say:[NSString stringWithFormat:@"“%@” is not an address.", _line.stringValue]]; return; }
    _line.stringValue = u.absoluteString;
    [_page loadRequest:[NSURLRequest requestWithURL:u]];
    [self.window makeFirstResponder:_page];
}

/// Shows a message of ours in place of a page.
- (void)say:(NSString *)what {
    NSString *t = what;
    for (NSArray *p in @[ @[ @"&", @"&amp;" ], @[ @"<", @"&lt;" ], @[ @">", @"&gt;" ] ]) t = [t stringByReplacingOccurrencesOfString:p[0] withString:p[1]];
    [_page loadHTMLString:[NSString stringWithFormat:@"<meta name=color-scheme content='light dark'><title>Not shown</title><p style='font:13px -apple-system;margin:24px'>%@</p>", t] baseURL:nil];
}

- (BOOL)control:(NSControl *)c textView:(NSTextView *)t doCommandBySelector:(SEL)what {
    (void)c; (void)t;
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
        if ([k isEqual:@"r"]) { [self again]; return YES; }
        if ([k isEqual:@"["]) { [self goBack]; return YES; }
        if ([k isEqual:@"]"]) { [self goForward]; return YES; }
        if ([k isEqual:@"w"]) { [self leave]; return YES; }
    }
    return [super performKeyEquivalent:e];
}

// What a page may do ----------------------------------------------------------

/// Only web pages: a page cannot open files or start other apps.
- (void)webView:(WKWebView *)w decidePolicyForNavigationAction:(WKNavigationAction *)a decisionHandler:(void (^)(WKNavigationActionPolicy))answer {
    (void)w;
    BOOL ok = [@[ @"http", @"https", @"about", @"blob", @"data" ] containsObject:a.request.URL.scheme.lowercaseString ?: @""];
    answer(ok && !a.shouldPerformDownload ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (void)webView:(WKWebView *)w decidePolicyForNavigationResponse:(WKNavigationResponse *)r decisionHandler:(void (^)(WKNavigationResponsePolicy))answer {
    (void)w;
    if (r.canShowMIMEType) { answer(WKNavigationResponsePolicyAllow); return; }
    answer(WKNavigationResponsePolicyCancel);
    if (r.isForMainFrame) [self say:@"This is a download, which the browser beside the terminal does not take."];
}

/// A link for a new window opens here.
- (WKWebView *)webView:(WKWebView *)w createWebViewWithConfiguration:(WKWebViewConfiguration *)c forNavigationAction:(WKNavigationAction *)a windowFeatures:(WKWindowFeatures *)f {
    (void)c; (void)f;
    if (!a.targetFrame) [w loadRequest:a.request];
    return nil;
}

- (void)webView:(WKWebView *)w requestMediaCapturePermissionForOrigin:(WKSecurityOrigin *)o initiatedByFrame:(WKFrameInfo *)f type:(WKMediaCaptureType)t decisionHandler:(void (^)(WKPermissionDecision))answer {
    (void)w; (void)o; (void)f; (void)t;
    answer(WKPermissionDecisionDeny);
}

- (void)webView:(WKWebView *)w didCommitNavigation:(WKNavigation *)n {
    (void)n;
    // Not while the person types there, and not for our own messages.
    if (!_line.currentEditor && [w.URL.scheme hasPrefix:@"http"]) _line.stringValue = w.URL.absoluteString;
    [self settle];
}

- (void)webView:(WKWebView *)w didFinishNavigation:(WKNavigation *)n { (void)w; (void)n; [self settle]; }

- (void)webView:(WKWebView *)w didFailProvisionalNavigation:(WKNavigation *)n withError:(NSError *)e {
    (void)w; (void)n;
    // Given up for another page, or refused above.
    if (e.code == NSURLErrorCancelled || [e.domain isEqual:@"WebKitErrorDomain"]) return;
    [self say:e.localizedDescription];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)w { (void)w; [self say:@"This page has stopped. Load it again."]; }

@end

// For Blood -------------------------------------------------------------------

/// The pages by window. A window that is gone takes its page along.
static NSMapTable<NSNumber *, HsmWeb *> *pages(void) {
    static NSMapTable *all;
    if (!all) all = [NSMapTable strongToWeakObjectsMapTable];
    return all;
}

void hsm_web_place(uint64_t host, uint64_t wake, double x, double y, double w, double h, uint32_t shown, uint32_t dark) {
    HsmWeb *p = [pages() objectForKey:@(host)];
    if (!shown) {
        if (!p || p.hidden) return;
        NSResponder *r = p.window.firstResponder;
        if ([r isKindOfClass:NSView.class] && [(NSView *)r isDescendantOf:p]) [p release_keys];
        p.hidden = YES;
        return;
    }
    BOOL fresh = !p;
    if (fresh) {
        NSWindow *win = NSApp.keyWindow ?: NSApp.mainWindow;
        if (!win.contentView) return;
        p = [[HsmWeb alloc] initWithFrame:NSMakeRect(0, 0, w, h)];
        p.host = host;
        [win.contentView addSubview:p];
        [pages() setObject:p forKey:@(host)];
    }
    p.wake = wake;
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
        [p.window makeFirstResponder:p.page.URL ? p.page : p.line];
    }
}

uint32_t hsm_web_left(uint64_t host) {
    HsmWeb *p = [pages() objectForKey:@(host)];
    BOOL left = p.left;
    p.left = NO;
    return left;
}
