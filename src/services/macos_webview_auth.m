#import <Cocoa/Cocoa.h>
#import <WebKit/WebKit.h>
#import <sys/stat.h>

@interface PhaennaWebViewAuthDelegate : NSObject <NSApplicationDelegate, NSWindowDelegate, WKUIDelegate>
@property (nonatomic, strong) NSWindow *window;
@property (nonatomic, strong) WKWebView *webView;
@property (nonatomic, strong) NSTimer *pollTimer;
@property (nonatomic, strong) NSTimer *timeoutTimer;
@property (nonatomic, copy) NSString *loginUrl;
@property (nonatomic, copy) NSString *outputPath;
@property (nonatomic, copy) NSString *windowTitle;
@property (nonatomic, assign) int exitCode;
@property (nonatomic, assign) BOOL finished;
@property (nonatomic, assign) BOOL capturing;
@property (nonatomic, assign) int readyTicks;
@end

static BOOL phaenna_is_youtube_domain(NSString *domain) {
    if (!domain) return NO;
    NSString *d = [[domain lowercaseString] stringByTrimmingCharactersInSet:
                   [NSCharacterSet characterSetWithCharactersInString:@"."]];
    return [d isEqualToString:@"youtube.com"]
        || [d hasSuffix:@".youtube.com"];
}

static BOOL phaenna_is_google_or_yt_domain(NSString *domain) {
    if (!domain) return NO;
    NSString *d = [[domain lowercaseString] stringByTrimmingCharactersInSet:
                   [NSCharacterSet characterSetWithCharactersInString:@"."]];
    return [d isEqualToString:@"youtube.com"]
        || [d hasSuffix:@".youtube.com"]
        || [d isEqualToString:@"google.com"]
        || [d hasSuffix:@".google.com"]
        || [d isEqualToString:@"googleusercontent.com"]
        || [d hasSuffix:@".googleusercontent.com"];
}

@implementation PhaennaWebViewAuthDelegate

- (void)cancelSignIn:(id)sender {
    (void)sender;
    [self finishWithCode:2];
}

- (void)setupEditMenu {
    NSMenu *mainMenu = [[NSMenu alloc] init];

    NSMenuItem *appMenuItem = [[NSMenuItem alloc] init];
    [mainMenu addItem:appMenuItem];
    NSMenu *appMenu = [[NSMenu alloc] init];
    NSMenuItem *closeWinItem = [[NSMenuItem alloc] initWithTitle:@"Close Window"
                                                          action:@selector(cancelSignIn:)
                                                   keyEquivalent:@"w"];
    closeWinItem.target = self;
    [appMenu addItem:closeWinItem];
    NSMenuItem *quitItem = [[NSMenuItem alloc] initWithTitle:@"Cancel Sign-In"
                                                      action:@selector(cancelSignIn:)
                                               keyEquivalent:@"q"];
    quitItem.target = self;
    [appMenu addItem:quitItem];
    [appMenuItem setSubmenu:appMenu];

    NSMenuItem *editMenuItem = [[NSMenuItem alloc] init];
    [mainMenu addItem:editMenuItem];
    NSMenu *editMenu = [[NSMenu alloc] initWithTitle:@"Edit"];
    [editMenu addItemWithTitle:@"Undo" action:@selector(undo:) keyEquivalent:@"z"];
    [editMenu addItemWithTitle:@"Redo" action:@selector(redo:) keyEquivalent:@"Z"];
    [editMenu addItem:[NSMenuItem separatorItem]];
    [editMenu addItemWithTitle:@"Cut" action:@selector(cut:) keyEquivalent:@"x"];
    [editMenu addItemWithTitle:@"Copy" action:@selector(copy:) keyEquivalent:@"c"];
    [editMenu addItemWithTitle:@"Paste" action:@selector(paste:) keyEquivalent:@"v"];
    [editMenu addItemWithTitle:@"Select All" action:@selector(selectAll:) keyEquivalent:@"a"];
    [editMenuItem setSubmenu:editMenu];

    [NSApp setMainMenu:mainMenu];
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    [self setupEditMenu];

    WKWebViewConfiguration *config = [[WKWebViewConfiguration alloc] init];
    config.websiteDataStore = [WKWebsiteDataStore nonPersistentDataStore];

    NSRect frame = NSMakeRect(0, 0, 520, 740);
    NSWindowStyleMask style = NSWindowStyleMaskTitled
                            | NSWindowStyleMaskClosable
                            | NSWindowStyleMaskMiniaturizable
                            | NSWindowStyleMaskResizable;

    self.window = [[NSWindow alloc] initWithContentRect:frame
                                              styleMask:style
                                                backing:NSBackingStoreBuffered
                                                  defer:NO];
    self.window.title = self.windowTitle.length > 0
        ? self.windowTitle
        : @"Phaenna — Sign in with Google";
    self.window.delegate = self;
    [self.window center];

    self.webView = [[WKWebView alloc] initWithFrame:self.window.contentView.bounds
                                      configuration:config];
    self.webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    self.webView.UIDelegate = self;
    self.webView.customUserAgent =
        @"Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 "
        @"(KHTML, like Gecko) Version/18.2 Safari/605.1.15";

    [self.window setContentView:self.webView];
    [self.window makeKeyAndOrderFront:nil];
    // Use runtime selector check instead of `@available(...)` so Clang does not emit
    // `___isPlatformVersionAtLeast` (which lives in libclang_rt.osx.a and is omitted by
    // rustc's `-nodefaultlibs` linker invocation under LTO/dead_strip on macOS).
    #pragma clang diagnostic push
    #pragma clang diagnostic ignored "-Wdeprecated-declarations"
    #pragma clang diagnostic ignored "-Wunguarded-availability-new"
    if ([NSApp respondsToSelector:@selector(activate)]) {
        [NSApp activate];
    } else {
        [NSApp activateIgnoringOtherApps:YES];
    }
    #pragma clang diagnostic pop

    NSURL *url = [NSURL URLWithString:self.loginUrl];
    if (url) {
        [self.webView loadRequest:[NSURLRequest requestWithURL:url]];
    }

    self.pollTimer = [NSTimer scheduledTimerWithTimeInterval:0.75
                                                      target:self
                                                    selector:@selector(pollCookies:)
                                                    userInfo:nil
                                                     repeats:YES];
    self.timeoutTimer = [NSTimer scheduledTimerWithTimeInterval:300.0
                                                         target:self
                                                       selector:@selector(onTimeout:)
                                                       userInfo:nil
                                                        repeats:NO];
}

- (WKWebView *)webView:(WKWebView *)webView
    createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration
               forNavigationAction:(WKNavigationAction *)navigationAction
                    windowFeatures:(WKWindowFeatures *)windowFeatures {
    (void)configuration;
    (void)windowFeatures;
    if (!navigationAction.targetFrame.isMainFrame && navigationAction.request) {
        [webView loadRequest:navigationAction.request];
    }
    return nil;
}

- (void)finishWithCode:(int)code {
    if (self.finished) return;
    self.finished = YES;
    self.exitCode = code;
    [self.pollTimer invalidate];
    self.pollTimer = nil;
    [self.timeoutTimer invalidate];
    self.timeoutTimer = nil;
    [self.window orderOut:nil];
    [NSApp stop:nil];
    // Post a dummy event so the runloop exits immediately.
    NSEvent *ev = [NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                     location:NSZeroPoint
                                modifierFlags:0
                                    timestamp:0
                                 windowNumber:0
                                      context:nil
                                      subtype:0
                                        data1:0
                                        data2:0];
    [NSApp postEvent:ev atStart:YES];
}

- (void)pollCookies:(NSTimer *)timer {
    (void)timer;
    if (self.finished || self.capturing || !self.webView) return;

    NSString *currentUrl = self.webView.URL.absoluteString ?: @"";
    if ([currentUrl containsString:@"accounts.google.com"]
        || ![currentUrl containsString:@"youtube.com"]
        || [currentUrl containsString:@"/signin"]) {
        self.readyTicks = 0;
        return;
    }

    self.capturing = YES;
    WKHTTPCookieStore *store = self.webView.configuration.websiteDataStore.httpCookieStore;
    [store getAllCookies:^(NSArray<NSHTTPCookie *> *cookies) {
        if (self.finished) return;

        BOOL hasYtLoginInfo = NO;
        BOOL hasYtSapisid = NO;
        BOOL hasYtSid = NO;
        NSMutableArray<NSDictionary *> *exported = [NSMutableArray array];

        for (NSHTTPCookie *c in cookies) {
            if (!phaenna_is_google_or_yt_domain(c.domain)) continue;
            if (c.expiresDate && [c.expiresDate timeIntervalSinceNow] <= 0) continue;
            NSString *name = c.name ?: @"";
            NSString *value = c.value ?: @"";
            if (name.length == 0 || value.length == 0) continue;

            if (phaenna_is_youtube_domain(c.domain)) {
                if ([name isEqualToString:@"LOGIN_INFO"]) {
                    hasYtLoginInfo = YES;
                } else if ([name isEqualToString:@"SAPISID"]
                           || [name isEqualToString:@"__Secure-3PAPISID"]
                           || [name isEqualToString:@"__Secure-1PAPISID"]) {
                    hasYtSapisid = YES;
                } else if ([name isEqualToString:@"SID"]
                           || [name isEqualToString:@"__Secure-3PSID"]
                           || [name isEqualToString:@"__Secure-1PSID"]) {
                    hasYtSid = YES;
                }
            }

            double expires = c.expiresDate ? [c.expiresDate timeIntervalSince1970] : 0.0;
            [exported addObject:@{
                @"name": name,
                @"value": value,
                @"domain": c.domain ?: @".youtube.com",
                @"path": c.path ?: @"/",
                @"secure": @(c.isSecure),
                @"expires": @(expires)
            }];
        }

        if (!hasYtLoginInfo || !hasYtSapisid || !hasYtSid) {
            self.readyTicks = 0;
            self.capturing = NO;
            return;
        }

        // Wait for YouTube page load + 2 settle ticks (~1.5s) so trailing YouTube cookies
        // (SIDCC, __Secure-3PSIDTS, etc.) flush before export; cap wait at 4 ticks if background XHRs keep isLoading=YES.
        if ((self.webView.isLoading && self.readyTicks < 4) || self.readyTicks < 2) {
            self.readyTicks += 1;
            self.capturing = NO;
            return;
        }

        NSError *err = nil;
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:exported
                                                           options:0
                                                             error:&err];
        if (!jsonData || err) {
            self.capturing = NO;
            return;
        }

        if ([jsonData writeToFile:self.outputPath options:NSDataWritingAtomic error:&err]) {
            chmod(self.outputPath.fileSystemRepresentation, 0600);
            [self finishWithCode:0];
        } else {
            self.capturing = NO;
        }
    }];
}

- (void)onTimeout:(NSTimer *)timer {
    (void)timer;
    [self finishWithCode:3];
}

- (void)windowWillClose:(NSNotification *)notification {
    (void)notification;
    if (!self.finished) {
        [self finishWithCode:2];
    }
}

@end

int phaenna_macos_webview_login(const char *login_url,
                                const char *output_json_path,
                                const char *window_title) {
    if (!login_url || !output_json_path) {
        return 3;
    }
    // Enforce owner-only permissions (0600) from creation for any cookie file written.
    umask(0077);
    @autoreleasepool {
        NSApplication *app = [NSApplication sharedApplication];
        [app setActivationPolicy:NSApplicationActivationPolicyRegular];

        PhaennaWebViewAuthDelegate *delegate = [[PhaennaWebViewAuthDelegate alloc] init];
        delegate.loginUrl = [NSString stringWithUTF8String:login_url];
        delegate.outputPath = [NSString stringWithUTF8String:output_json_path];
        delegate.windowTitle = window_title
            ? [NSString stringWithUTF8String:window_title]
            : @"Phaenna — Sign in with Google";
        delegate.exitCode = 2;
        delegate.finished = NO;
        delegate.capturing = NO;
        delegate.readyTicks = 0;

        [app setDelegate:delegate];
        [app run];
        return delegate.exitCode;
    }
}
