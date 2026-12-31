// Web pages with an address line and a strip of tabs, laid over a window of the
// terminal. Blood decides which tabs there are and where each view goes; this
// shows them and reports what happened.
// Blood's shell passes the mouse and keys on to views that lie above its own.
#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <Carbon/Carbon.h>
#import <CommonCrypto/CommonDigest.h>
#import <WebKit/WebKit.h>
#import <objc/runtime.h>
#include "limits_bridge.h"

extern uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b);

static const CGFloat BAR = 34;
/// Views from here up are panes, whose tabs Blood keeps. Below, the one beside a window.
static const uint64_t PANES = 1ULL << 40;

// Read the system preference independently of the appearance we set on
// the terminal window, which may still be displaying the previous theme.
uint32_t hsm_web_reduce_motion(void) {
    return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion ? 1 : 0;
}

uint32_t hsm_web_appearance(void) {
    NSString *style = [NSUserDefaults.standardUserDefaults stringForKey:@"AppleInterfaceStyle"];
    return [style isEqualToString:@"Dark"] ? 2 : 1;
}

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

/// Put into every page: what it prints and what it asks for, told to the terminal
/// as `console` and `request` lines. A page can write what it likes there, so
/// the lines are only ever shown.
static NSString *const WATCHING = @"(()=>{const send=(k,t)=>{try{webkit.messageHandlers.seen.postMessage([k,String(t).slice(0,8000)])}catch(e){}};"
    "for(const l of ['log','info','warn','error','debug']){const was=console[l];console[l]=function(...a){send('console',l+' '+a.map(x=>{try{return typeof x==='string'?x:JSON.stringify(x)}catch(e){return String(x)}}).join(' '));return was.apply(this,a)}}"
    "addEventListener('error',e=>send('console','uncaught '+e.message+' '+e.filename+':'+e.lineno));"
    "addEventListener('unhandledrejection',e=>send('console','uncaught '+e.reason));"
    // A request is told as its line, then its headers and the start of each body,
    // marked `>` for what went out and `<` for what came back.
    "const head=(m,h)=>[...new Headers(h||[])].map(([k,v])=>m+' '+k+': '+v+'\\n').join('');"
    "const part=(m,b)=>typeof b==='string'&&b?m+m+' '+b.slice(0,3000)+'\\n':'';"
    "const text=t=>!t||/text|json|xml|javascript|urlencoded/i.test(t);"
    "const peek=async r=>{if(!r.body||!text(r.headers.get('content-type')))return '';let t='';const d=new TextDecoder(),rd=r.clone().body.getReader(),stop=new Promise(x=>setTimeout(x,1000,{done:true}));"
    "while(t.length<3000){const n=await Promise.race([rd.read(),stop]);if(n.done)break;t+=d.decode(n.value,{stream:true})}rd.cancel().catch(()=>{});return t};"
    "const f=window.fetch;window.fetch=function(i,o){const m=(o&&o.method)||(i&&i.method)||'GET',u=new URL((i&&i.url)||i,location.href).href,"
    "out=head('>',(o&&o.headers)||(i&&i.headers))+part('>',o&&o.body);"
    "return f.apply(this,arguments).then(r=>{const line=m+' '+r.status+' '+u+'\\n'+out+head('<',r.headers);peek(r).then(b=>send('request',line+part('<',b)),()=>send('request',line));return r},e=>{send('request',m+' failed '+u+' '+e+'\\n'+out);throw e})};"
    "const X=XMLHttpRequest.prototype,open=X.open,set=X.setRequestHeader,go=X.send;"
    "X.open=function(m,u){this.__bt={m,u:new URL(u,location.href).href,out:''};return open.apply(this,arguments)};"
    "X.setRequestHeader=function(k,v){if(this.__bt)this.__bt.out+='> '+k+': '+v+'\\n';return set.apply(this,arguments)};"
    "X.send=function(b){const q=this.__bt;if(q)this.addEventListener('loadend',()=>{const back=this.getAllResponseHeaders().trim().split(/\\r\\n/).filter(x=>x).map(x=>'< '+x+'\\n').join('');"
    "let got='';try{got=this.responseType===''||this.responseType==='text'?this.responseText:''}catch(e){}"
    "send('request',q.m+' '+(this.status||'failed')+' '+q.u+'\\n'+q.out+part('>',b)+back+part('<',text(this.getResponseHeader('content-type'))?got:''))},{once:true});return go.apply(this,arguments)};"
    "new PerformanceObserver(l=>{for(const e of l.getEntries())if(e.initiatorType!=='fetch'&&e.initiatorType!=='xmlhttprequest')send('request','GET '+(e.responseStatus||'-')+' '+e.name+' ('+e.initiatorType+')')}).observe({type:'resource',buffered:true})})()";

/// The key codes of keys that are named, and what they type.
static BOOL named_key(NSString *name, unsigned short *code, NSString **typed) {
    static NSDictionary *all;
    if (!all) all = @{ @"enter": @[ @36, @"\r" ], @"tab": @[ @48, @"\t" ], @"esc": @[ @53, @"\x1b" ], @"backspace": @[ @51, @"\x7f" ],
        @"delete": @[ @117, @"\uF728" ], @"space": @[ @49, @" " ], @"up": @[ @126, @"\uF700" ], @"down": @[ @125, @"\uF701" ],
        @"left": @[ @123, @"\uF702" ], @"right": @[ @124, @"\uF703" ], @"home": @[ @115, @"\uF729" ], @"end": @[ @119, @"\uF72B" ],
        @"page-up": @[ @116, @"\uF72C" ], @"page-down": @[ @121, @"\uF72D" ] };
    NSArray *k = all[name];
    if (k) { *code = [k[0] unsignedShortValue]; *typed = k[1]; return YES; }
    if (name.length != 1) return NO;
    *code = 0;
    *typed = name;
    return YES;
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
/// The loaded ones by path, so that one can be taken out again.
static NSMutableDictionary *loaded;

static void unload_extension(NSString *path, void (^told)(NSString *)) {
    if (@available(macOS 15.4, *)) {
        WKWebExtensionContext *c = loaded[path];
        NSError *bad = nil;
        if (c && ![(WKWebExtensionController *)extensions unloadExtensionContext:c error:&bad]) { told(bad.localizedDescription); return; }
        [loaded removeObjectForKey:path];
        told(nil);
    } else {
        told(@"WebExtensions need macOS 15.4");
    }
}

static void load_extension(NSString *path, void (^told)(NSString *)) {
    if (@available(macOS 15.4, *)) {
        if (!extensions) extensions = [WKWebExtensionController new];
        [WKWebExtension extensionWithResourceBaseURL:[NSURL fileURLWithPath:path isDirectory:![path hasSuffix:@".zip"]] completionHandler:^(WKWebExtension *e, NSError *err) {
            if (!e) { told(err.localizedDescription); return; }
            WKWebExtensionContext *c = [[WKWebExtensionContext alloc] initForExtension:e];
            // The person named the folder, which is the yes for what it asks.
            for (WKWebExtensionPermission p in e.requestedPermissions) [c setPermissionStatus:WKWebExtensionContextPermissionStatusGrantedExplicitly forPermission:p];
            for (WKWebExtensionMatchPattern *p in e.allRequestedMatchPatterns) [c setPermissionStatus:WKWebExtensionContextPermissionStatusGrantedExplicitly forMatchPattern:p];
            NSError *bad = nil;
            if (![(WKWebExtensionController *)extensions loadExtensionContext:c error:&bad]) { told(bad.localizedDescription); return; }
            if (!loaded) loaded = [NSMutableDictionary new];
            loaded[path] = c;
            told(nil);
        }];
    } else {
        told(@"WebExtensions need macOS 15.4");
    }
}

@interface HsmWeb : NSView <WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate, NSTextFieldDelegate, NSSearchFieldDelegate, WKScriptMessageHandler>
@property(nonatomic) uint64_t view, host, wake;
@property(nonatomic) BOOL left;
/// The tab in sight.
@property(nonatomic, strong) WKWebView *page;
/// The one file a view may show: the whiteboard's page.
@property(nonatomic, strong) NSURL *own;
/// What the next file chooser of a page is answered with.
@property(nonatomic, strong) NSArray<NSURL *> *files;
/// A page's question that waits, and the bar that asks it.
@property(nonatomic, copy) void (^reply)(BOOL, NSString *);
@property(nonatomic, strong) NSStackView *question;
@property(nonatomic, strong) NSTextField *answerField;
@property(nonatomic, strong) NSTimer *taping;
@property(nonatomic, strong) AVAssetWriter *tape;
@property(nonatomic, strong) AVAssetWriterInput *tapeInput;
@property(nonatomic, strong) AVAssetWriterInputPixelBufferAdaptor *tapeFrames;
@property(nonatomic) NSInteger taped;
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
    [how.userContentController addScriptMessageHandler:self name:@"canvas"];
    if (_view >= PANES) {
        [how.userContentController addScriptMessageHandler:self name:@"seen"];
        [how.userContentController addUserScript:[[WKUserScript alloc] initWithSource:WATCHING injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:NO]];
    }
    // Extensions were added for the person's own pages, not for an agent's.
    if (@available(macOS 15.4, *)) { if (extensions && ![_profile isEqual:@"agents"]) how.webExtensionController = extensions; }
    w = [[WKWebView alloc] initWithFrame:_holder.bounds configuration:how];
    w.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    w.navigationDelegate = self;
    w.UIDelegate = self;
    w.allowsBackForwardNavigationGestures = YES;
    if (@available(macOS 13.3, *)) w.inspectable = YES;
    w.hidden = YES;
    [_holder addSubview:w];
    _tabs[id] = w;
    // A title may come after the page has loaded, and a script may change it.
    [w addObserver:self forKeyPath:@"title" options:0 context:NULL];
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
    [w removeObserver:self forKeyPath:@"title"];
    [w.configuration.userContentController removeScriptMessageHandlerForName:@"canvas"];
    if (_view >= PANES) [w.configuration.userContentController removeScriptMessageHandlerForName:@"seen"];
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

/// What the whiteboard's page sends to be saved. Pages from the web are not heard.
- (void)userContentController:(WKUserContentController *)c didReceiveScriptMessage:(WKScriptMessage *)m {
    if ([m.name isEqual:@"seen"]) {
        NSArray *b = [m.body isKindOfClass:NSArray.class] ? m.body : nil;
        if (b.count == 2 && [b[0] isKindOfClass:NSString.class] && [b[1] isKindOfClass:NSString.class]) [self tell:@[ @"seen", b[0], b[1] ]];
    } else if (m.frameInfo.request.URL.isFileURL && [m.body isKindOfClass:NSString.class]) {
        [self tell:@[ @"message", m.body ]];
    }
}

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
    BOOL ok = [@[ @"http", @"https", @"about", @"blob", @"data", @"webkit-extension" ] containsObject:s]
        || (a.request.URL.isFileURL && [a.request.URL.path isEqual:_own.path]);
    answer(!ok ? WKNavigationActionPolicyCancel : a.shouldPerformDownload ? WKNavigationActionPolicyDownload : WKNavigationActionPolicyAllow);
}

- (void)webView:(WKWebView *)w decidePolicyForNavigationResponse:(WKNavigationResponse *)r decisionHandler:(void (^)(WKNavigationResponsePolicy))answer {
    if (r.isForMainFrame && _view >= PANES && [r.response isKindOfClass:NSHTTPURLResponse.class]) {
        NSMutableString *line = [NSMutableString stringWithFormat:@"GET %ld %@ (page)", (long)[(NSHTTPURLResponse *)r.response statusCode], r.response.URL.absoluteString];
        [[(NSHTTPURLResponse *)r.response allHeaderFields] enumerateKeysAndObjectsUsingBlock:^(id k, id v, BOOL *stop) { (void)stop; [line appendFormat:@"\n< %@: %@", k, v]; }];
        [self tell:@[ @"seen", @"request", line ]];
    }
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
    if (_files) { answer(_files); _files = nil; return; }
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.allowsMultipleSelection = p.allowsMultipleSelection;
    panel.canChooseDirectories = p.allowsDirectories;
    answer([panel runModal] == NSModalResponseOK ? panel.URLs : nil);
}

// A page's questions are asked in a bar over it, so that they hold up neither
// the terminal nor a program, which answers with `browser dialog`.

- (void)ask:(NSString *)kind says:(NSString *)message with:(NSString *)typed reply:(void (^)(BOOL, NSString *))reply {
    if (_reply) { reply(NO, nil); return; }
    _reply = reply;
    NSTextField *said = [NSTextField wrappingLabelWithString:message];
    _answerField = [NSTextField textFieldWithString:typed ?: @""];
    _answerField.hidden = ![kind isEqual:@"prompt"];
    NSButton *yes = [NSButton buttonWithTitle:@"OK" target:self action:@selector(agree)];
    NSButton *no = [NSButton buttonWithTitle:@"Cancel" target:self action:@selector(refuse)];
    no.hidden = [kind isEqual:@"alert"];
    _question = [NSStackView stackViewWithViews:@[ said, _answerField, no, yes ]];
    _question.edgeInsets = NSEdgeInsetsMake(8, 10, 8, 10);
    _question.wantsLayer = YES;
    _question.layer.backgroundColor = NSColor.windowBackgroundColor.CGColor;
    _question.translatesAutoresizingMaskIntoConstraints = NO;
    [_holder addSubview:_question];
    [_question.leadingAnchor constraintEqualToAnchor:_holder.leadingAnchor].active = YES;
    [_question.trailingAnchor constraintEqualToAnchor:_holder.trailingAnchor].active = YES;
    [_question.topAnchor constraintEqualToAnchor:_holder.topAnchor].active = YES;
    [self tell:@[ @"dialog", kind, message ]];
}

- (void)answer:(BOOL)yes text:(NSString *)text {
    void (^reply)(BOOL, NSString *) = _reply;
    if (!reply) return;
    _reply = nil;
    [_question removeFromSuperview];
    [self tell:@[ @"dialog", @"closed", @"" ]];
    reply(yes, text);
}

- (void)agree { [self answer:YES text:_answerField.stringValue]; }
- (void)refuse { [self answer:NO text:nil]; }

- (void)webView:(WKWebView *)w runJavaScriptAlertPanelWithMessage:(NSString *)m initiatedByFrame:(WKFrameInfo *)f completionHandler:(void (^)(void))done {
    (void)w; (void)f;
    [self ask:@"alert" says:m with:nil reply:^(BOOL yes, NSString *t) { (void)yes; (void)t; done(); }];
}

- (void)webView:(WKWebView *)w runJavaScriptConfirmPanelWithMessage:(NSString *)m initiatedByFrame:(WKFrameInfo *)f completionHandler:(void (^)(BOOL))done {
    (void)w; (void)f;
    [self ask:@"confirm" says:m with:nil reply:^(BOOL yes, NSString *t) { (void)t; done(yes); }];
}

- (void)webView:(WKWebView *)w runJavaScriptTextInputPanelWithPrompt:(NSString *)m defaultText:(NSString *)d initiatedByFrame:(WKFrameInfo *)f completionHandler:(void (^)(NSString *))done {
    (void)w; (void)f;
    [self ask:@"prompt" says:m with:d reply:^(BOOL yes, NSString *t) { done(yes ? t : nil); }];
}

// Real keys and pointer, sent to the page -------------------------------------

/// `ctrl-`, `alt-`, `cmd-` and `shift-` before a key's name. The keyboard is
/// borrowed for the press and given back.
- (BOOL)press:(NSString *)chord {
    NSEventModifierFlags held = 0;
    NSString *name = chord;
    NSDictionary *mods = @{ @"ctrl-": @(NSEventModifierFlagControl), @"alt-": @(NSEventModifierFlagOption), @"cmd-": @(NSEventModifierFlagCommand), @"shift-": @(NSEventModifierFlagShift) };
    for (BOOL more = YES; more;) {
        more = NO;
        for (NSString *m in mods) {
            if (![name hasPrefix:m] || name.length == m.length) continue;
            held |= [mods[m] unsignedIntegerValue];
            name = [name substringFromIndex:m.length];
            more = YES;
        }
    }
    unsigned short code = 0;
    NSString *typed = nil;
    if (!_page.window || !named_key(name, &code, &typed)) return NO;
    NSResponder *was = self.window.firstResponder;
    [self.window makeFirstResponder:_page];
    for (NSNumber *kind in @[ @(NSEventTypeKeyDown), @(NSEventTypeKeyUp) ]) {
        NSEvent *e = [NSEvent keyEventWithType:kind.unsignedIntegerValue location:NSZeroPoint modifierFlags:held
                                     timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:self.window.windowNumber context:nil
                                    characters:typed charactersIgnoringModifiers:typed isARepeat:NO keyCode:code];
        if (e.type == NSEventTypeKeyDown) [_page keyDown:e]; else [_page keyUp:e];
    }
    [self.window makeFirstResponder:was];
    return YES;
}

/// At `x`, `y` of the page, counted from its top left corner.
- (BOOL)pointer:(NSString *)what x:(double)x y:(double)y {
    if (!_page.window) return NO;
    NSPoint at = [_page convertPoint:NSMakePoint(x, _page.isFlipped ? y : _page.bounds.size.height - y) toView:nil];
    NSArray<NSNumber *> *kinds = [what isEqual:@"move"] ? @[ @(NSEventTypeMouseMoved) ] : [what isEqual:@"down"] ? @[ @(NSEventTypeLeftMouseDown) ]
        : [what isEqual:@"up"] ? @[ @(NSEventTypeLeftMouseUp) ] : @[ @(NSEventTypeMouseMoved), @(NSEventTypeLeftMouseDown), @(NSEventTypeLeftMouseUp) ];
    for (NSNumber *kind in kinds) {
        NSEvent *e = [NSEvent mouseEventWithType:kind.unsignedIntegerValue location:at modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
                                    windowNumber:self.window.windowNumber context:nil eventNumber:0 clickCount:1 pressure:1];
        if (e.type == NSEventTypeMouseMoved) [_page mouseMoved:e];
        else if (e.type == NSEventTypeLeftMouseDown) [_page mouseDown:e];
        else [_page mouseUp:e];
    }
    return YES;
}

// A recording of the page -----------------------------------------------------

- (void)record:(NSString *)path request:(NSString *)req {
    if (_tape || !_page || _page.bounds.size.width < 16) { [self result:req ok:NO text:_tape ? @"it is recording already" : @"there is no page to record"]; return; }
    NSInteger w = (NSInteger)_page.bounds.size.width & ~1, h = (NSInteger)_page.bounds.size.height & ~1;
    [NSFileManager.defaultManager removeItemAtPath:path error:nil];
    NSError *bad = nil;
    _tape = [AVAssetWriter assetWriterWithURL:[NSURL fileURLWithPath:path] fileType:AVFileTypeQuickTimeMovie error:&bad];
    _tapeInput = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:@{ AVVideoCodecKey: AVVideoCodecTypeH264, AVVideoWidthKey: @(w), AVVideoHeightKey: @(h) }];
    _tapeFrames = [AVAssetWriterInputPixelBufferAdaptor assetWriterInputPixelBufferAdaptorWithAssetWriterInput:_tapeInput sourcePixelBufferAttributes:@{
        (id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32ARGB), (id)kCVPixelBufferWidthKey: @(w), (id)kCVPixelBufferHeightKey: @(h) }];
    if (_tape) [_tape addInput:_tapeInput];
    if (!_tape || ![_tape startWriting]) { _tape = nil; [self result:req ok:NO text:bad.localizedDescription ?: @"the recording could not be started"]; return; }
    [_tape startSessionAtSourceTime:kCMTimeZero];
    _taped = 0;
    NSDate *from = NSDate.date;
    __weak HsmWeb *me = self;
    _taping = [NSTimer scheduledTimerWithTimeInterval:0.1 repeats:YES block:^(NSTimer *t) {
        (void)t;
        [me frame:CMTimeMakeWithSeconds(-from.timeIntervalSinceNow, 600) width:w height:h];
    }];
    [self result:req ok:YES text:path];
}

- (void)frame:(CMTime)at width:(NSInteger)w height:(NSInteger)h {
    [_page takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *image, NSError *e) {
        (void)e;
        CGImageRef cg = [image CGImageForProposedRect:NULL context:nil hints:nil];
        CVPixelBufferRef buffer = NULL;
        if (!cg || !self.tape || !self.tapeInput.readyForMoreMediaData || !self.tapeFrames.pixelBufferPool) return;
        if (CVPixelBufferPoolCreatePixelBuffer(NULL, self.tapeFrames.pixelBufferPool, &buffer) != kCVReturnSuccess) return;
        CVPixelBufferLockBaseAddress(buffer, 0);
        CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
        CGContextRef into = CGBitmapContextCreate(CVPixelBufferGetBaseAddress(buffer), (size_t)w, (size_t)h, 8, CVPixelBufferGetBytesPerRow(buffer), space, (CGBitmapInfo)kCGImageAlphaNoneSkipFirst);
        CGContextDrawImage(into, CGRectMake(0, 0, w, h), cg);
        CGContextRelease(into);
        CGColorSpaceRelease(space);
        CVPixelBufferUnlockBaseAddress(buffer, 0);
        if ([self.tapeFrames appendPixelBuffer:buffer withPresentationTime:at]) self.taped++;
        CVPixelBufferRelease(buffer);
    }];
}

- (void)stop:(NSString *)req {
    if (!_tape) { [self result:req ok:NO text:@"it is not recording"]; return; }
    [_taping invalidate];
    _taping = nil;
    AVAssetWriter *tape = _tape;
    NSInteger frames = _taped;
    _tape = nil;
    [_tapeInput markAsFinished];
    [tape finishWritingWithCompletionHandler:^{
        dispatch_async(dispatch_get_main_queue(), ^{
            BOOL ok = tape.status == AVAssetWriterStatusCompleted && frames > 0;
            [self result:req ok:ok text:ok ? tape.outputURL.path : @"nothing was recorded"];
        });
    }];
}

- (void)pdf:(NSString *)path request:(NSString *)req {
    if (!_page) { [self result:req ok:NO text:@"there is no page"]; return; }
    [_page createPDFWithConfiguration:nil completionHandler:^(NSData *pdf, NSError *e) {
        BOOL wrote = [pdf writeToFile:path atomically:YES];
        [self result:req ok:wrote text:wrote ? path : e.localizedDescription ?: @"the PDF could not be written"];
    }];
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

- (void)observeValueForKeyPath:(NSString *)path ofObject:(id)of change:(NSDictionary *)change context:(void *)context {
    (void)path; (void)change; (void)context;
    [self report:of];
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

/// Whether the page shown is on its way, for `browser wait`.
- (void)loading:(WKWebView *)w is:(BOOL)on {
    if (w == _page && _view >= PANES) [self tell:@[ @"load", on ? @"1" : @"0" ]];
}

- (void)webView:(WKWebView *)w didStartProvisionalNavigation:(WKNavigation *)n { (void)n; [self loading:w is:YES]; }

- (void)webView:(WKWebView *)w didFailNavigation:(WKNavigation *)n withError:(NSError *)e { (void)n; (void)e; [self loading:w is:NO]; }

- (void)webView:(WKWebView *)w didFinishNavigation:(WKNavigation *)n { (void)n; [self settle]; [self report:w]; [self loading:w is:NO]; }

- (void)webView:(WKWebView *)w didFailProvisionalNavigation:(WKNavigation *)n withError:(NSError *)e {
    (void)n;
    if (e.code != NSURLErrorCancelled) [self loading:w is:NO];
    // Given up for another page, or turned into a download above.
    if (e.code == NSURLErrorCancelled || [e.domain isEqual:@"WebKitErrorDomain"]) return;
    if (w == _page) [self say:e.localizedDescription];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)w { if (w == _page) [self say:@"This page has stopped. Load it again."]; }

// What Blood asks ----------------------------------------------------------------

- (void)result:(NSString *)req ok:(BOOL)ok text:(NSString *)text { [self tell:@[ @"result", req, ok ? @"ok" : @"err", text ?: @"" ]]; }

- (void)eval:(NSString *)script request:(NSString *)req {
    if (!_page) { [self result:req ok:NO text:@"there is no page"]; return; }
    void (^told)(id, NSError *) = ^(id r, NSError *e) {
        if (e) [self result:req ok:NO text:e.userInfo[@"WKJavaScriptExceptionMessage"] ?: e.localizedDescription];
        else [self result:req ok:YES text:r && r != NSNull.null ? [NSString stringWithFormat:@"%@", r] : @""];
    };
    // A script's value is answered as soon as it is there, before anything it set
    // going, such as a dialog, holds up the page. Only a promise is waited for.
    // A page that forbids `eval` gets the script as it is.
    NSData *json = [NSJSONSerialization dataWithJSONObject:@[ script ] options:0 error:nil];
    NSString *quoted = [[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding];
    NSString *first = [NSString stringWithFormat:@"(()=>{const r=(0,eval)(%@[0]);if(r&&typeof r.then==='function'){window.__btWaited=r;return '__bterm_promise__'}return r})()", quoted];
    [_page evaluateJavaScript:first completionHandler:^(id r, NSError *e) {
        NSString *why = e.userInfo[@"WKJavaScriptExceptionMessage"];
        if ([why hasPrefix:@"EvalError"]) { [self.page evaluateJavaScript:script completionHandler:told]; return; }
        if (e || ![r isEqual:@"__bterm_promise__"]) { told(r, e); return; }
        [self.page callAsyncJavaScript:@"const p=window.__btWaited;delete window.__btWaited;return await p" arguments:nil inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:told];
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

// The system, apart from any page -----------------------------------------------

static BOOL wants_secure;
static NSStatusItem *item;
static NSString *item_menu = @"";

static void reopen(id self, SEL _cmd, NSMenuItem *chosen) {
    (void)self; (void)_cmd;
    [NSApp unhide:nil];
    [waiting() addObject:[NSString stringWithFormat:@"0\treopen\t%ld", (long)chosen.tag]];
}

/// What a closed window's menu line calls, made once.
static id reopener(void) {
    static id target;
    if (!target) {
        Class made = objc_allocateClassPair(NSObject.class, "HsmReopen", 0);
        class_addMethod(made, @selector(reopen:), (IMP)reopen, "v@:@");
        objc_registerClassPair(made);
        target = [made new];
    }
    return target;
}

/// Only while this app is in front, as Terminal does: other apps keep theirs.
static void secure_now(void) {
    static BOOL on;
    BOOL want = wants_secure && NSApp.isActive;
    if (want == on) return;
    on = want;
    if (want) EnableSecureEventInput(); else DisableSecureEventInput();
}

static void secure(BOOL want) {
    static BOOL watching;
    if (!watching) {
        watching = YES;
        for (NSNotificationName name in @[ NSApplicationDidBecomeActiveNotification, NSApplicationDidResignActiveNotification ])
            [NSNotificationCenter.defaultCenter addObserverForName:name object:nil queue:nil usingBlock:^(NSNotification *n) { (void)n; secure_now(); }];
    }
    wants_secure = want;
    secure_now();
}

/// The menu bar's item: its title, or none when empty. A click brings the app forward.
static void status(NSString *title, NSString *closed) {
    if (!title.length) {
        if (item) [NSStatusBar.systemStatusBar removeStatusItem:item];
        item = nil;
        return;
    }
    if (!item) {
        item = [NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
    }
    item.button.title = title;
    item_menu = [closed copy];
    if (!closed.length) {
        // With nothing to reopen, a click brings the app forward.
        item.menu = nil;
        item.button.target = NSApp;
        item.button.action = @selector(unhide:);
        return;
    }
    NSMenu *menu = [NSMenu new];
    [menu addItemWithTitle:@"Show Blood Terminal" action:@selector(unhide:) keyEquivalent:@""].target = NSApp;
    [menu addItem:NSMenuItem.separatorItem];
    for (NSString *line in [closed componentsSeparatedByString:@"\n"]) {
        NSRange gap = [line rangeOfString:@" "];
        if (gap.location == NSNotFound) continue;
        NSString *label = [@"Reopen Window: " stringByAppendingString:[line substringFromIndex:gap.location + 1]];
        NSMenuItem *entry = [menu addItemWithTitle:label action:@selector(reopen:) keyEquivalent:@""];
        entry.target = reopener();
        entry.tag = line.integerValue;
    }
    item.menu = menu;
}

/// What of the above holds now, a line each.
uint64_t hsm_web_state(char *into, uint64_t room) {
    NSString *s = [NSString stringWithFormat:@"secure %@\nmenu bar %@\n",
        !wants_secure ? @"off" : IsSecureEventInputEnabled() && NSApp.isActive ? @"on" : @"wanted",
        item ? item.button.title : @"-"];
    for (NSString *line in [item_menu componentsSeparatedByString:@"\n"])
        if (line.length) s = [s stringByAppendingFormat:@"reopen %@\n", line];
    // No window can be seen: minimised, hidden or covered.
    BOOL opened = NO, seen = NO;
    for (NSWindow *w in NSApp.windows) {
        if (!(w.styleMask & NSWindowStyleMaskTitled)) continue;
        opened = YES;
        if (w.occlusionState & NSWindowOcclusionStateVisible) seen = YES;
    }
    if (opened && !seen) s = [s stringByAppendingString:@"hidden\n"];
    NSData *d = [s dataUsingEncoding:NSUTF8StringEncoding];
    if (d.length <= room) memcpy(into, d.bytes, d.length);
    return d.length;
}

// Files, folders and links the system asks this app to open -----------------------

@interface HsmOpens : NSObject
@end
@implementation HsmOpens
- (void)report:(NSString *)what {
    if (what.length) [waiting() addObject:[NSString stringWithFormat:@"0\topen\t%@", flat(what)]];
}
- (void)files:(NSAppleEventDescriptor *)event reply:(NSAppleEventDescriptor *)reply {
    (void)reply;
    NSAppleEventDescriptor *list = [[event paramDescriptorForKeyword:keyDirectObject] coerceToDescriptorType:typeAEList];
    for (NSInteger i = 1; i <= list.numberOfItems; i++) [self report:[list descriptorAtIndex:i].fileURLValue.path];
}
/// `bterm://open?path=/a/folder`. Only a path is taken from it: nothing is run.
- (void)link:(NSAppleEventDescriptor *)event reply:(NSAppleEventDescriptor *)reply {
    (void)reply;
    NSURLComponents *u = [NSURLComponents componentsWithString:[event paramDescriptorForKeyword:keyDirectObject].stringValue ?: @""];
    if (![u.scheme isEqual:@"bterm"] || ![u.host isEqual:@"open"]) return;
    for (NSURLQueryItem *q in u.queryItems)
        if ([q.name isEqual:@"path"] && [q.value hasPrefix:@"/"]) [self report:q.value];
}
@end

/// Asked for before the app has finished starting, so that what it was started with is heard.
__attribute__((constructor)) static void hsm_web_listen(void) {
    [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationWillFinishLaunchingNotification object:nil queue:nil usingBlock:^(NSNotification *n) {
        (void)n;
        static HsmOpens *opens;
        opens = [HsmOpens new];
        NSAppleEventManager *events = NSAppleEventManager.sharedAppleEventManager;
        [events setEventHandler:opens andSelector:@selector(files:reply:) forEventClass:kCoreEventClass andEventID:kAEOpenDocuments];
        [events setEventHandler:opens andSelector:@selector(link:reply:) forEventClass:kInternetEventClass andEventID:kAEGetURL];
    }];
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
    if ([verb isEqual:@"secure"]) { secure([w[1] isEqual:@"1"]); return; }
    if ([verb isEqual:@"status"]) { status(w[1], w[2]); return; }
    if ([verb isEqual:@"allow"] || [verb isEqual:@"deny"]) {
        grants()[[NSString stringWithFormat:@"%@ %@", w[1], w[2]]] = @([verb isEqual:@"allow"]);
        return;
    }
    if ([verb isEqual:@"gone"]) {
        HsmWeb *p = [pages() objectForKey:@(view)];
        [p release_keys];
        for (NSNumber *id in p.tabs.allKeys) [p close:id];
        [p removeFromSuperview];
        [pages() removeObjectForKey:@(view)];
        [unplaced() removeObjectForKey:@(view)];
        return;
    }
    HsmWeb *p = view_numbered(view);
    if ([verb isEqual:@"ext"]) {
        NSString *req = w[1];
        load_extension(w[2], ^(NSString *bad) { [p result:req ok:!bad text:bad ?: @"loaded"]; });
    } else if ([verb isEqual:@"unext"]) {
        NSString *req = w[1];
        unload_extension(w[2], ^(NSString *bad) { [p result:req ok:!bad text:bad ?: @"removed"]; });
    } else if ([verb isEqual:@"profile"]) {
        p.profile = w[1];
    } else if ([verb isEqual:@"tab"]) {
        [p select:@(w[1].longLongValue)];
        NSURL *file = [w[2] hasPrefix:@"file://"] ? [NSURL fileURLWithPath:[w[2] substringFromIndex:7]] : nil;
        if (file) p.own = file;
        if (file) [p.page loadFileURL:file allowingReadAccessToURL:file.URLByDeletingLastPathComponent];
        else if (w[2].length) [p load:w[2]];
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
    } else if ([verb isEqual:@"inspect"]) {
        // WebKit's own inspector, which it offers no public call for.
        id inspector = [p.page respondsToSelector:NSSelectorFromString(@"_inspector")] ? [p.page valueForKey:@"_inspector"] : nil;
        BOOL can = [inspector respondsToSelector:NSSelectorFromString(@"show")];
        if (can) [NSApp sendAction:NSSelectorFromString(@"show") to:inspector from:nil];
        [p result:w[1] ok:can text:can ? @"" : @"this macOS offers no inspector"];
    } else if ([verb isEqual:@"find"]) {
        [p find:w[1] backwards:NO];
    } else if ([verb isEqual:@"eval"]) {
        [p eval:w[2] request:w[1]];
    } else if ([verb isEqual:@"shot"]) {
        [p capture:w[2] request:w[1]];
    } else if ([verb isEqual:@"pdf"]) {
        [p pdf:w[2] request:w[1]];
    } else if ([verb isEqual:@"record"]) {
        [p record:w[2] request:w[1]];
    } else if ([verb isEqual:@"unrecord"]) {
        [p stop:w[1]];
    } else if ([verb isEqual:@"key"]) {
        BOOL ok = [p press:w[2]];
        [p result:w[1] ok:ok text:ok ? @"" : @"there is no such key, or the pane is not shown"];
    } else if ([verb isEqual:@"mouse"]) {
        NSArray<NSString *> *at = [w[2] componentsSeparatedByString:@" "];
        BOOL ok = at.count == 3 && [p pointer:at[0] x:at[1].doubleValue y:at[2].doubleValue];
        [p result:w[1] ok:ok text:ok ? @"" : @"the pane is not shown"];
    } else if ([verb isEqual:@"dialog"]) {
        BOOL waiting_one = p.reply != nil;
        [p answer:[w[2] hasPrefix:@"accept"] text:w[2].length > 7 ? [w[2] substringFromIndex:7] : p.answerField.stringValue];
        [p result:w[1] ok:waiting_one text:waiting_one ? @"" : @"no dialog is waiting"];
    } else if ([verb isEqual:@"files"]) {
        NSMutableArray<NSURL *> *chosen = [NSMutableArray new];
        for (NSUInteger i = 1; i < w.count; i++) if (w[i].length) [chosen addObject:[NSURL fileURLWithPath:w[i]]];
        p.files = chosen;
    }
}

/// The next thing that happened, or nothing: its length, cut to `room`.
uint64_t hsm_web_take(char *into, uint64_t room) {
    NSString *line = waiting().firstObject;
    if (!line) return 0;
    [waiting() removeObjectAtIndex:0];
    NSData *d = [line dataUsingEncoding:NSUTF8StringEncoding];
    uint64_t n = d.length;
    if (n > room) { [waiting() insertObject:line atIndex:0]; return n; }
    memcpy(into, d.bytes, n);
    return n;
}

uint32_t hsm_web_left(uint64_t view) {
    HsmWeb *p = [pages() objectForKey:@(view)];
    BOOL left = p.left;
    p.left = NO;
    return left;
}
