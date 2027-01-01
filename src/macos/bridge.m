#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <Vision/Vision.h>
#import <stdatomic.h>
#import <stdbool.h>
#import <stdint.h>
#import <stdio.h>
#import <string.h>

typedef struct {
    uint32_t display_id;
    int32_t x;
    int32_t y;
    uint32_t w;
    uint32_t h;
    uint32_t pixel_w;
    uint32_t pixel_h;
    uint32_t scale_pct;
    bool primary;
} ShDisplayInfo;

typedef struct {
    uint64_t window_id;
    int32_t x;
    int32_t y;
    int32_t w;
    int32_t h;
    bool has_bounds;
    bool is_spotlight;
    int32_t pid;
} ShFrontWindow;

typedef struct {
    int32_t kind;      // 1=KeyDown, 2=KeyUp, 3=FlagsChanged, 4=MouseMove, 5=MouseDown, 6=MouseUp, 7=Wheel
    uint16_t keycode;
    uint64_t flags;
    int32_t x;
    int32_t y;
    int32_t dx;
    int32_t dy;
    int32_t button;
    int64_t tag;
} ShEventData;

typedef void (*ShFrameCallback)(void *ctx, const uint8_t *base, uint32_t w, uint32_t h, uint32_t bytes_per_row);
typedef bool (*ShTapCallback)(void *ctx, const ShEventData *ev);
typedef void (*ShTapReadyCallback)(void *ctx, bool ok, uintptr_t run_loop_ptr, const char *err);

static void copy_cstr(const char *src, char *buf, size_t cap) {
    if (!buf || cap == 0) {
        return;
    }
    if (!src) {
        buf[0] = '\0';
        return;
    }
    size_t len = strlen(src);
    if (len >= cap) {
        len = cap - 1;
    }
    memcpy(buf, src, len);
    buf[len] = '\0';
}

static void copy_nsstring(NSString *s, char *buf, size_t cap) {
    if (!buf || cap == 0) {
        return;
    }
    if (!s || s.length == 0) {
        buf[0] = '\0';
        return;
    }
    const char *utf8 = [s UTF8String];
    copy_cstr(utf8, buf, cap);
}

static NSString *strip_app_suffix(NSString *s) {
    if (!s) {
        return nil;
    }
    NSString *trimmed = [s stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
    if (trimmed.length > 4 && [[trimmed lowercaseString] hasSuffix:@".app"]) {
        return [trimmed substringToIndex:trimmed.length - 4];
    }
    return trimmed;
}

// ---------------------------------------------------------------------------
// Permissions
// ---------------------------------------------------------------------------

bool sh_preflight_screen_capture(void) {
    return CGPreflightScreenCaptureAccess();
}

bool sh_request_screen_capture(void) {
    return CGRequestScreenCaptureAccess();
}

bool sh_is_accessibility_trusted(bool prompt) {
    if (!prompt) {
        return AXIsProcessTrusted();
    }
    if ([NSThread isMainThread]) {
        NSDictionary *opts = @{(__bridge NSString *)kAXTrustedCheckOptionPrompt: @YES};
        return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts);
    }
    if (AXIsProcessTrusted()) {
        return true;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        NSDictionary *opts = @{(__bridge NSString *)kAXTrustedCheckOptionPrompt: @YES};
        (void)AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts);
    });
    return false;
}

bool sh_preflight_listen_event(void) {
    return CGPreflightListenEventAccess();
}

bool sh_request_listen_event(void) {
    return CGRequestListenEventAccess();
}

int32_t sh_microphone_auth_status(void) {
    return (int32_t)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
}

bool sh_request_microphone_access(void) {
    @autoreleasepool {
        AVAuthorizationStatus st = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
        if (st == AVAuthorizationStatusAuthorized) {
            return true;
        }
        if (st != AVAuthorizationStatusNotDetermined) {
            return false;
        }
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL ok) {
            (void)ok;
        }];
        return false;
    }
}

void sh_open_privacy_pane(const char *pane) {
    @autoreleasepool {
        if (!pane || pane[0] == '\0') {
            return;
        }
        NSString *s = [NSString stringWithFormat:@"x-apple.systempreferences:com.apple.preference.security?%s", pane];
        NSURL *url = [NSURL URLWithString:s];
        if (url) {
            [[NSWorkspace sharedWorkspace] openURL:url];
        }
    }
}

// ---------------------------------------------------------------------------
// Displays & Frontmost Window
// ---------------------------------------------------------------------------

size_t sh_list_displays(ShDisplayInfo *out, size_t cap) {
    if (!out || cap == 0) {
        return 0;
    }
    uint32_t count = 0;
    if (CGGetActiveDisplayList(0, NULL, &count) != kCGErrorSuccess || count == 0) {
        return 0;
    }
    if (count > cap) {
        count = (uint32_t)cap;
    }
    CGDirectDisplayID *ids = (CGDirectDisplayID *)calloc(count, sizeof(CGDirectDisplayID));
    if (!ids) {
        return 0;
    }
    CGError err = CGGetActiveDisplayList(count, ids, &count);
    if (err != kCGErrorSuccess) {
        free(ids);
        return 0;
    }
    size_t written = 0;
    for (uint32_t i = 0; i < count; i++) {
        CGDirectDisplayID did = ids[i];
        CGRect b = CGDisplayBounds(did);
        if (b.size.width <= 0 || b.size.height <= 0) {
            continue;
        }
        CGDisplayModeRef mode = CGDisplayCopyDisplayMode(did);
        uint32_t pw = (uint32_t)llround(b.size.width);
        uint32_t ph = (uint32_t)llround(b.size.height);
        if (mode) {
            size_t mpw = CGDisplayModeGetPixelWidth(mode);
            size_t mph = CGDisplayModeGetPixelHeight(mode);
            if (mpw > 0 && mph > 0) {
                pw = (uint32_t)mpw;
                ph = (uint32_t)mph;
            }
            CGDisplayModeRelease(mode);
        }
        uint32_t scale_pct = (uint32_t)llround(((double)pw / b.size.width) * 100.0);
        if (scale_pct == 0) {
            scale_pct = 100;
        }
        out[written] = (ShDisplayInfo){
            .display_id = (uint32_t)did,
            .x = (int32_t)llround(b.origin.x),
            .y = (int32_t)llround(b.origin.y),
            .w = (uint32_t)llround(b.size.width),
            .h = (uint32_t)llround(b.size.height),
            .pixel_w = pw,
            .pixel_h = ph,
            .scale_pct = scale_pct,
            .primary = CGDisplayIsMain(did) != 0,
        };
        written++;
    }
    free(ids);
    return written;
}

bool sh_front_window(ShFrontWindow *out, char *title_buf, size_t title_cap) {
    @autoreleasepool {
        if (title_buf && title_cap > 0) {
            title_buf[0] = '\0';
        }
        if (out) {
            memset(out, 0, sizeof(*out));
        }

        uint64_t wid = 0;
        bool has_bounds = false;
        bool is_spotlight = false;
        int32_t pid = 0;
        int32_t wx = 0, wy = 0, ww = 0, wh = 0;
        NSString *chosen_title = nil;

        // CGWindowListCopyWindowInfo is a direct WindowServer query in exact front-to-back
        // z-order; unlike NSWorkspace.frontmostApplication it stays fresh without pumping NSRunLoop.
        CFArrayRef list = CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID
        );
        if (list) {
            CFIndex n = CFArrayGetCount(list);
            for (CFIndex i = 0; i < n; i++) {
                NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(list, i);
                if (!info) {
                    continue;
                }
                NSString *owner_name = info[(__bridge NSString *)kCGWindowOwnerName];
                NSNumber *layer_num = info[(__bridge NSString *)kCGWindowLayer];
                int layer = layer_num ? [layer_num intValue] : 0;
                if (!is_spotlight && layer > 0 && owner_name && [owner_name isEqualToString:@"Spotlight"]) {
                    NSDictionary *bdict = info[(__bridge NSString *)kCGWindowBounds];
                    CGRect r = CGRectZero;
                    if (bdict && CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bdict, &r)) {
                        if (r.size.width > 120.0 && r.size.height > 40.0) {
                            is_spotlight = true;
                        }
                    }
                }
                if (has_bounds || layer != 0) {
                    continue;
                }
                NSNumber *alpha_num = info[(__bridge NSString *)kCGWindowAlpha];
                if (alpha_num && [alpha_num doubleValue] <= 0.0) {
                    continue;
                }
                NSDictionary *bdict = info[(__bridge NSString *)kCGWindowBounds];
                CGRect r = CGRectZero;
                if (!bdict || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bdict, &r)) {
                    continue;
                }
                if (r.size.width <= 1.0 || r.size.height <= 1.0) {
                    continue;
                }
                NSNumber *num = info[(__bridge NSString *)kCGWindowNumber];
                if (num) {
                    wid = (uint64_t)[num unsignedLongLongValue];
                }
                NSNumber *owner_pid = info[(__bridge NSString *)kCGWindowOwnerPID];
                if (owner_pid) {
                    pid = (int32_t)[owner_pid intValue];
                }
                wx = (int32_t)llround(r.origin.x);
                wy = (int32_t)llround(r.origin.y);
                ww = (int32_t)llround(r.size.width);
                wh = (int32_t)llround(r.size.height);
                has_bounds = true;
                NSString *name = info[(__bridge NSString *)kCGWindowName];
                chosen_title = (name && name.length > 0) ? name : (owner_name ?: @"");
                if (owner_name && [owner_name isEqualToString:@"Spotlight"]) {
                    is_spotlight = true;
                }
            }
            CFRelease(list);
        }

        if (!has_bounds) {
            NSRunningApplication *app = [[NSWorkspace sharedWorkspace] frontmostApplication];
            if (!app) {
                return false;
            }
            pid = (int32_t)app.processIdentifier;
            wid = pid > 0 ? (((uint64_t)(uint32_t)pid) << 32) : 0;
            NSString *bundle_id = app.bundleIdentifier ?: @"";
            if ([bundle_id isEqualToString:@"com.apple.Spotlight"]) {
                is_spotlight = true;
            }
            chosen_title = app.localizedName ?: @"";
        }

        if (wid == 0 && pid > 0) {
            wid = ((uint64_t)(uint32_t)pid) << 32;
        }
        if (out) {
            out->window_id = wid;
            out->x = wx;
            out->y = wy;
            out->w = ww;
            out->h = wh;
            out->has_bounds = has_bounds;
            out->is_spotlight = is_spotlight;
            out->pid = pid;
        }
        copy_nsstring(chosen_title, title_buf, title_cap);
        return true;
    }
}

bool sh_is_app_frontmost(const char *app_path_or_name) {
    @autoreleasepool {
        if (!app_path_or_name || app_path_or_name[0] == '\0') {
            return false;
        }
        NSString *q = [NSString stringWithUTF8String:app_path_or_name];
        if (!q || q.length == 0) {
            return false;
        }
        NSString *qname = strip_app_suffix(q.lastPathComponent);

        int32_t top_pid = 0;
        NSString *top_owner = nil;
        CFArrayRef list = CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID
        );
        if (list) {
            CFIndex n = CFArrayGetCount(list);
            for (CFIndex i = 0; i < n; i++) {
                NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(list, i);
                if (!info) {
                    continue;
                }
                NSNumber *layer_num = info[(__bridge NSString *)kCGWindowLayer];
                if (!layer_num || [layer_num intValue] != 0) {
                    continue;
                }
                NSNumber *alpha_num = info[(__bridge NSString *)kCGWindowAlpha];
                if (alpha_num && [alpha_num doubleValue] <= 0.0) {
                    continue;
                }
                NSDictionary *bdict = info[(__bridge NSString *)kCGWindowBounds];
                CGRect r = CGRectZero;
                if (!bdict || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bdict, &r)) {
                    continue;
                }
                if (r.size.width <= 1.0 || r.size.height <= 1.0) {
                    continue;
                }
                NSNumber *owner_pid = info[(__bridge NSString *)kCGWindowOwnerPID];
                if (owner_pid) {
                    top_pid = (int32_t)[owner_pid intValue];
                }
                top_owner = info[(__bridge NSString *)kCGWindowOwnerName];
                break;
            }
            CFRelease(list);
        }

        if (top_owner && qname) {
            NSString *owner_stripped = strip_app_suffix(top_owner);
            if (owner_stripped && [owner_stripped caseInsensitiveCompare:qname] == NSOrderedSame) {
                return true;
            }
        }
        NSRunningApplication *app = (top_pid > 0)
            ? [NSRunningApplication runningApplicationWithProcessIdentifier:(pid_t)top_pid]
            : [[NSWorkspace sharedWorkspace] frontmostApplication];
        if (!app) {
            return false;
        }
        NSString *bpath = app.bundleURL ? app.bundleURL.path : nil;
        if (bpath && [bpath caseInsensitiveCompare:q] == NSOrderedSame) {
            return true;
        }
        NSString *loc = app.localizedName ? strip_app_suffix(app.localizedName) : nil;
        return loc && qname && [loc caseInsensitiveCompare:qname] == NSOrderedSame;
    }
}

// ---------------------------------------------------------------------------
// Localized .app Names
// ---------------------------------------------------------------------------

static NSString *pick_bundle_name_from_dict(NSDictionary *d) {
    if (![d isKindOfClass:[NSDictionary class]]) {
        return nil;
    }
    NSString *disp = d[@"CFBundleDisplayName"];
    if ([disp isKindOfClass:[NSString class]] && disp.length > 0) {
        return strip_app_suffix(disp);
    }
    NSString *name = d[@"CFBundleName"];
    if ([name isKindOfClass:[NSString class]] && name.length > 0) {
        return strip_app_suffix(name);
    }
    return nil;
}

bool sh_app_localized_names(const char *app_path, char *zh_buf, size_t zh_cap, char *en_buf, size_t en_cap) {
    @autoreleasepool {
        if (zh_buf && zh_cap > 0) {
            zh_buf[0] = '\0';
        }
        if (en_buf && en_cap > 0) {
            en_buf[0] = '\0';
        }
        if (!app_path || app_path[0] == '\0') {
            return false;
        }
        NSString *path = [NSString stringWithUTF8String:app_path];
        if (!path) {
            return false;
        }
        NSString *zh_name = nil;
        NSString *en_name = nil;

        NSString *loctable_path = [path stringByAppendingPathComponent:@"Contents/Resources/InfoPlist.loctable"];
        NSDictionary *loctable = [NSDictionary dictionaryWithContentsOfFile:loctable_path];
        if ([loctable isKindOfClass:[NSDictionary class]]) {
            for (NSString *lang in @[@"zh_CN", @"zh-Hans", @"zh_Hans", @"zh-Hans_CN"]) {
                NSString *found = pick_bundle_name_from_dict(loctable[lang]);
                if (found.length > 0) {
                    zh_name = found;
                    break;
                }
            }
            for (NSString *lang in @[@"en", @"en_US", @"Base"]) {
                NSString *found = pick_bundle_name_from_dict(loctable[lang]);
                if (found.length > 0) {
                    en_name = found;
                    break;
                }
            }
        }
        if (!zh_name) {
            for (NSString *lproj in @[@"zh-Hans.lproj", @"zh_CN.lproj", @"zh_Hans.lproj"]) {
                NSString *p = [path stringByAppendingPathComponent:
                    [NSString stringWithFormat:@"Contents/Resources/%@/InfoPlist.strings", lproj]];
                NSDictionary *d = [NSDictionary dictionaryWithContentsOfFile:p];
                NSString *found = pick_bundle_name_from_dict(d);
                if (found.length > 0) {
                    zh_name = found;
                    break;
                }
            }
        }
        if (!en_name) {
            NSString *plist_path = [path stringByAppendingPathComponent:@"Contents/Info.plist"];
            NSDictionary *info = [NSDictionary dictionaryWithContentsOfFile:plist_path];
            en_name = pick_bundle_name_from_dict(info);
        }
        copy_nsstring(zh_name, zh_buf, zh_cap);
        copy_nsstring(en_name, en_buf, en_cap);
        return (zh_name.length > 0) || (en_name.length > 0);
    }
}

// ---------------------------------------------------------------------------
// ScreenCaptureKit Stream
// ---------------------------------------------------------------------------

@interface ShCaptureDelegate : NSObject <SCStreamOutput, SCStreamDelegate> {
@public
    ShFrameCallback _cb;
    void *_ctx;
    NSLock *_cbLock;
    atomic_bool _active;
    atomic_bool _stopped;
    NSLock *_errLock;
    NSString *_lastError;
}
- (void)setError:(NSString *)err;
- (NSString *)lastError;
- (void)deactivate;
@end

@implementation ShCaptureDelegate

- (instancetype)initWithCallback:(ShFrameCallback)cb ctx:(void *)ctx {
    self = [super init];
    if (self) {
        _cb = cb;
        _ctx = ctx;
        _cbLock = [[NSLock alloc] init];
        _errLock = [[NSLock alloc] init];
        atomic_store(&_active, true);
        atomic_store(&_stopped, false);
        _lastError = nil;
    }
    return self;
}

- (void)setError:(NSString *)err {
    [_errLock lock];
    _lastError = err;
    [_errLock unlock];
}

- (NSString *)lastError {
    [_errLock lock];
    NSString *copy = [_lastError copy];
    [_errLock unlock];
    return copy;
}

- (void)deactivate {
    [_cbLock lock];
    atomic_store(&_active, false);
    _cb = NULL;
    _ctx = NULL;
    [_cbLock unlock];
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer ofType:(SCStreamOutputType)type {
    (void)stream;
    if (type != SCStreamOutputTypeScreen || !sampleBuffer || !CMSampleBufferIsValid(sampleBuffer)) {
        return;
    }
    if (!atomic_load(&_active)) {
        return;
    }
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    if (attachments && CFArrayGetCount(attachments) > 0) {
        NSDictionary *meta = (__bridge NSDictionary *)CFArrayGetValueAtIndex(attachments, 0);
        NSNumber *status = meta ? meta[SCStreamFrameInfoStatus] : nil;
        if (status && [status integerValue] != SCFrameStatusComplete) {
            return;
        }
    }
    CVImageBufferRef image = CMSampleBufferGetImageBuffer(sampleBuffer);
    if (!image) {
        return;
    }
    if (CVPixelBufferLockBaseAddress(image, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        return;
    }
    const uint8_t *base = (const uint8_t *)CVPixelBufferGetBaseAddress(image);
    size_t w = CVPixelBufferGetWidth(image);
    size_t h = CVPixelBufferGetHeight(image);
    size_t bpr = CVPixelBufferGetBytesPerRow(image);
    if (base && w > 0 && h > 0 && bpr >= w * 4) {
        [_cbLock lock];
        if (atomic_load(&_active) && _cb) {
            _cb(_ctx, base, (uint32_t)w, (uint32_t)h, (uint32_t)bpr);
        }
        [_cbLock unlock];
    }
    CVPixelBufferUnlockBaseAddress(image, kCVPixelBufferLock_ReadOnly);
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;
    if (error) {
        [self setError:[error localizedDescription]];
    }
    atomic_store(&_stopped, true);
}

@end

@interface ShCaptureHandle : NSObject
@property (nonatomic, strong) SCStream *stream;
@property (nonatomic, strong) ShCaptureDelegate *delegate;
@property (nonatomic, strong) dispatch_queue_t queue;
@property (nonatomic, assign) uint32_t displayID;
@end

@implementation ShCaptureHandle
@end

static NSLock *g_excl_lock = nil;
static NSMutableSet<NSNumber *> *g_excluded_windows = nil;
static NSHashTable<ShCaptureHandle *> *g_active_streams = nil;
static dispatch_queue_t g_filter_queue = nil;

static void sh_init_excl_state(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        g_excl_lock = [[NSLock alloc] init];
        g_excluded_windows = [[NSMutableSet alloc] init];
        g_active_streams = [NSHashTable weakObjectsHashTable];
        g_filter_queue = dispatch_queue_create("com.sayhand.capture.filter", DISPATCH_QUEUE_SERIAL);
    });
}

static NSArray<SCWindow *> *sh_excluded_sc_windows(SCShareableContent *content) {
    sh_init_excl_state();
    [g_excl_lock lock];
    NSSet<NSNumber *> *ids = [g_excluded_windows copy];
    [g_excl_lock unlock];
    if (ids.count == 0 || !content) {
        return @[];
    }
    NSMutableArray<SCWindow *> *excl = [NSMutableArray array];
    for (SCWindow *w in content.windows) {
        if ([ids containsObject:@((uint32_t)w.windowID)]) {
            [excl addObject:w];
        }
    }
    return excl;
}

void sh_refresh_capture_filters(void) {
    sh_init_excl_state();
    dispatch_async(g_filter_queue, ^{
        @autoreleasepool {
            [g_excl_lock lock];
            NSArray<ShCaptureHandle *> *handles = [g_active_streams allObjects];
            [g_excl_lock unlock];
            if (handles.count == 0) {
                return;
            }
            [SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *sc, NSError *err) {
                (void)err;
                if (!sc) {
                    return;
                }
                NSArray<SCWindow *> *excl = sh_excluded_sc_windows(sc);
                for (ShCaptureHandle *h in handles) {
                    if (atomic_load(&h.delegate->_stopped)) {
                        continue;
                    }
                    SCDisplay *target = nil;
                    for (SCDisplay *d in sc.displays) {
                        if (d.displayID == h.displayID) {
                            target = d;
                            break;
                        }
                    }
                    if (!target) {
                        continue;
                    }
                    SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excl];
                    [h.stream updateContentFilter:filter completionHandler:nil];
                }
            }];
        }
    });
}

void sh_register_excluded_window(uint32_t window_id, bool excluded) {
    if (window_id == 0) {
        return;
    }
    sh_init_excl_state();
    bool changed = false;
    [g_excl_lock lock];
    NSNumber *key = @(window_id);
    if (excluded) {
        if (![g_excluded_windows containsObject:key]) {
            [g_excluded_windows addObject:key];
            changed = true;
        }
    } else {
        if ([g_excluded_windows containsObject:key]) {
            [g_excluded_windows removeObject:key];
            changed = true;
        }
    }
    [g_excl_lock unlock];
    if (changed) {
        sh_refresh_capture_filters();
    }
}

void *sh_capture_start(
    uint32_t display_id,
    uint32_t width,
    uint32_t height,
    uint32_t fps,
    ShFrameCallback cb,
    void *ctx,
    char *err_buf,
    size_t err_cap
) {
    @autoreleasepool {
        if (err_buf && err_cap > 0) {
            err_buf[0] = '\0';
        }
        if (!cb || width == 0 || height == 0) {
            copy_cstr("invalid capture parameters", err_buf, err_cap);
            return NULL;
        }
        if (!CGPreflightScreenCaptureAccess()) {
            copy_cstr("missing screen recording permission (CGPreflightScreenCaptureAccess=false)", err_buf, err_cap);
            return NULL;
        }

        __block SCShareableContent *content = nil;
        __block NSError *contentErr = nil;
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *sc, NSError *err) {
            content = sc;
            contentErr = err;
            dispatch_semaphore_signal(sem);
        }];
        if (dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 5LL * NSEC_PER_SEC)) != 0) {
            copy_cstr("timed out getting SCShareableContent", err_buf, err_cap);
            return NULL;
        }
        if (!content) {
            copy_nsstring(contentErr ? [contentErr localizedDescription] : @"SCShareableContent returned nil", err_buf, err_cap);
            return NULL;
        }

        SCDisplay *target = nil;
        for (SCDisplay *d in content.displays) {
            if (d.displayID == display_id) {
                target = d;
                break;
            }
        }
        if (!target) {
            copy_cstr("target display not found in SCShareableContent", err_buf, err_cap);
            return NULL;
        }

        NSArray<SCWindow *> *excl = sh_excluded_sc_windows(content);
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excl];
        SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
        cfg.width = width;
        cfg.height = height;
        uint32_t clamped_fps = fps < 1 ? 1 : (fps > 60 ? 60 : fps);
        cfg.minimumFrameInterval = CMTimeMake(1, (int32_t)clamped_fps);
        cfg.pixelFormat = kCVPixelFormatType_32BGRA;
        cfg.showsCursor = NO;
        cfg.scalesToFit = YES;
        cfg.queueDepth = 3;

        ShCaptureDelegate *delegate = [[ShCaptureDelegate alloc] initWithCallback:cb ctx:ctx];
        SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:delegate];
        dispatch_queue_t queue = dispatch_queue_create("com.sayhand.capture", DISPATCH_QUEUE_SERIAL);

        NSError *addErr = nil;
        if (![stream addStreamOutput:delegate type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:&addErr]) {
            [delegate deactivate];
            copy_nsstring(addErr ? [addErr localizedDescription] : @"addStreamOutput failed", err_buf, err_cap);
            return NULL;
        }

        __block NSError *startErr = nil;
        dispatch_semaphore_t startSem = dispatch_semaphore_create(0);
        [stream startCaptureWithCompletionHandler:^(NSError *err) {
            startErr = err;
            dispatch_semaphore_signal(startSem);
        }];
        if (dispatch_semaphore_wait(startSem, dispatch_time(DISPATCH_TIME_NOW, 5LL * NSEC_PER_SEC)) != 0) {
            [delegate deactivate];
            copy_cstr("timed out starting SCStream capture", err_buf, err_cap);
            return NULL;
        }
        if (startErr) {
            [delegate deactivate];
            copy_nsstring([startErr localizedDescription], err_buf, err_cap);
            return NULL;
        }

        ShCaptureHandle *handle = [[ShCaptureHandle alloc] init];
        handle.stream = stream;
        handle.delegate = delegate;
        handle.queue = queue;
        handle.displayID = display_id;
        sh_init_excl_state();
        [g_excl_lock lock];
        [g_active_streams addObject:handle];
        [g_excl_lock unlock];
        return (void *)CFBridgingRetain(handle);
    }
}

bool sh_capture_is_stopped(void *ptr, char *err_buf, size_t err_cap) {
    if (!ptr) {
        return true;
    }
    ShCaptureHandle *handle = (__bridge ShCaptureHandle *)ptr;
    bool stopped = atomic_load(&handle.delegate->_stopped);
    if (stopped && err_buf && err_cap > 0) {
        copy_nsstring([handle.delegate lastError], err_buf, err_cap);
    }
    return stopped;
}

void sh_capture_stop(void *ptr) {
    @autoreleasepool {
        if (!ptr) {
            return;
        }
        ShCaptureHandle *handle = (ShCaptureHandle *)CFBridgingRelease(ptr);
        sh_init_excl_state();
        [g_excl_lock lock];
        [g_active_streams removeObject:handle];
        [g_excl_lock unlock];
        [handle.delegate deactivate];
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [handle.stream stopCaptureWithCompletionHandler:^(NSError *err) {
            (void)err;
            dispatch_semaphore_signal(sem);
        }];
        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 2LL * NSEC_PER_SEC));
    }
}

// ---------------------------------------------------------------------------
// CGEvent Injection Helpers
// ---------------------------------------------------------------------------

static CGEventSourceRef sh_private_source(void) {
    static CGEventSourceRef src = NULL;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        src = CGEventSourceCreate(kCGEventSourceStatePrivate);
    });
    return src;
}

void sh_cursor_pos(int32_t *x, int32_t *y) {
    CGEventRef ev = CGEventCreate(NULL);
    if (ev) {
        CGPoint p = CGEventGetLocation(ev);
        if (x) {
            *x = (int32_t)llround(p.x);
        }
        if (y) {
            *y = (int32_t)llround(p.y);
        }
        CFRelease(ev);
    } else {
        if (x) {
            *x = 0;
        }
        if (y) {
            *y = 0;
        }
    }
}

uint64_t sh_current_flags(void) {
    return (uint64_t)CGEventSourceFlagsState(kCGEventSourceStateCombinedSessionState);
}

uint32_t sh_current_buttons(void) {
    uint32_t mask = 0;
    if (CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState, kCGMouseButtonLeft)) {
        mask |= 1u;
    }
    if (CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState, kCGMouseButtonRight)) {
        mask |= 2u;
    }
    if (CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState, kCGMouseButtonCenter)) {
        mask |= 4u;
    }
    return mask;
}

double sh_seconds_since_last_input(void) {
    return CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateHIDSystemState, kCGAnyInputEventType);
}

bool sh_post_mouse_move(int32_t x, int32_t y, int32_t dragged_btn, uint64_t flags, int64_t tag) {
    CGEventType type = kCGEventMouseMoved;
    CGMouseButton btn = kCGMouseButtonLeft;
    if (dragged_btn == 0) {
        type = kCGEventLeftMouseDragged;
        btn = kCGMouseButtonLeft;
    } else if (dragged_btn == 1) {
        type = kCGEventRightMouseDragged;
        btn = kCGMouseButtonRight;
    } else if (dragged_btn == 2) {
        type = kCGEventOtherMouseDragged;
        btn = kCGMouseButtonCenter;
    }
    CGEventRef ev = CGEventCreateMouseEvent(sh_private_source(), type, CGPointMake((double)x, (double)y), btn);
    if (!ev) {
        return false;
    }
    CGEventSetFlags(ev, (CGEventFlags)flags);
    CGEventSetIntegerValueField(ev, kCGEventSourceUserData, tag);
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    return true;
}

bool sh_post_mouse_button(int32_t x, int32_t y, int32_t btn, bool down, int64_t click_state, uint64_t flags, int64_t tag) {
    CGEventType type;
    CGMouseButton cgbtn;
    if (btn == 0) {
        type = down ? kCGEventLeftMouseDown : kCGEventLeftMouseUp;
        cgbtn = kCGMouseButtonLeft;
    } else if (btn == 1) {
        type = down ? kCGEventRightMouseDown : kCGEventRightMouseUp;
        cgbtn = kCGMouseButtonRight;
    } else {
        type = down ? kCGEventOtherMouseDown : kCGEventOtherMouseUp;
        cgbtn = (CGMouseButton)btn;
    }
    CGEventRef ev = CGEventCreateMouseEvent(sh_private_source(), type, CGPointMake((double)x, (double)y), cgbtn);
    if (!ev) {
        return false;
    }
    CGEventSetIntegerValueField(ev, kCGMouseEventClickState, click_state);
    CGEventSetFlags(ev, (CGEventFlags)flags);
    CGEventSetIntegerValueField(ev, kCGEventSourceUserData, tag);
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    return true;
}

bool sh_post_key(uint16_t keycode, bool down, bool is_modifier, uint64_t flags, int64_t tag) {
    CGEventRef ev = CGEventCreateKeyboardEvent(sh_private_source(), (CGKeyCode)keycode, down);
    if (!ev) {
        return false;
    }
    if (is_modifier) {
        CGEventSetType(ev, kCGEventFlagsChanged);
    }
    CGEventSetFlags(ev, (CGEventFlags)flags);
    CGEventSetIntegerValueField(ev, kCGEventSourceUserData, tag);
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    return true;
}

bool sh_post_unicode(const uint16_t *units, size_t len, int64_t tag) {
    if (!units || len == 0) {
        return true;
    }
    CGEventSourceRef src = sh_private_source();
    CGEventRef down = CGEventCreateKeyboardEvent(src, 0, true);
    CGEventRef up = CGEventCreateKeyboardEvent(src, 0, false);
    if (!down || !up) {
        if (down) CFRelease(down);
        if (up) CFRelease(up);
        return false;
    }
    CGEventSetFlags(down, 0);
    CGEventSetFlags(up, 0);
    CGEventKeyboardSetUnicodeString(down, (UniCharCount)len, (const UniChar *)units);
    CGEventKeyboardSetUnicodeString(up, (UniCharCount)len, (const UniChar *)units);
    CGEventSetIntegerValueField(down, kCGEventSourceUserData, tag);
    CGEventSetIntegerValueField(up, kCGEventSourceUserData, tag);
    CGEventPost(kCGHIDEventTap, down);
    CGEventPost(kCGHIDEventTap, up);
    CFRelease(down);
    CFRelease(up);
    return true;
}

bool sh_post_wheel(int32_t lines, int64_t tag) {
    CGEventRef ev = CGEventCreateScrollWheelEvent(sh_private_source(), kCGScrollEventUnitLine, 1, lines);
    if (!ev) {
        return false;
    }
    CGEventSetIntegerValueField(ev, kCGEventSourceUserData, tag);
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    return true;
}

// ---------------------------------------------------------------------------
// CGEventTap Wrapper
// ---------------------------------------------------------------------------

typedef struct {
    ShTapCallback cb;
    void *ctx;
    CFMachPortRef tap;
} ShTapState;

static CGEventRef sh_tap_callback(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *refcon) {
    (void)proxy;
    ShTapState *st = (ShTapState *)refcon;
    if (!st) {
        return event;
    }
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        if (st->tap) {
            CGEventTapEnable(st->tap, true);
        }
        return event;
    }
    if (!event) {
        return event;
    }

    ShEventData data;
    memset(&data, 0, sizeof(data));
    data.tag = CGEventGetIntegerValueField(event, kCGEventSourceUserData);
    data.flags = (uint64_t)CGEventGetFlags(event);

    switch (type) {
        case kCGEventKeyDown:
            data.kind = 1;
            data.keycode = (uint16_t)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
            break;
        case kCGEventKeyUp:
            data.kind = 2;
            data.keycode = (uint16_t)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
            break;
        case kCGEventFlagsChanged:
            data.kind = 3;
            data.keycode = (uint16_t)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
            break;
        case kCGEventMouseMoved:
        case kCGEventLeftMouseDragged:
        case kCGEventRightMouseDragged:
        case kCGEventOtherMouseDragged: {
            data.kind = 4;
            CGPoint p = CGEventGetLocation(event);
            data.x = (int32_t)llround(p.x);
            data.y = (int32_t)llround(p.y);
            data.dx = (int32_t)CGEventGetIntegerValueField(event, kCGMouseEventDeltaX);
            data.dy = (int32_t)CGEventGetIntegerValueField(event, kCGMouseEventDeltaY);
            break;
        }
        case kCGEventLeftMouseDown:
        case kCGEventRightMouseDown:
        case kCGEventOtherMouseDown: {
            data.kind = 5;
            CGPoint p = CGEventGetLocation(event);
            data.x = (int32_t)llround(p.x);
            data.y = (int32_t)llround(p.y);
            data.button = (type == kCGEventLeftMouseDown) ? 0 :
                          (type == kCGEventRightMouseDown) ? 1 :
                          (int32_t)CGEventGetIntegerValueField(event, kCGMouseEventButtonNumber);
            break;
        }
        case kCGEventLeftMouseUp:
        case kCGEventRightMouseUp:
        case kCGEventOtherMouseUp: {
            data.kind = 6;
            CGPoint p = CGEventGetLocation(event);
            data.x = (int32_t)llround(p.x);
            data.y = (int32_t)llround(p.y);
            data.button = (type == kCGEventLeftMouseUp) ? 0 :
                          (type == kCGEventRightMouseUp) ? 1 :
                          (int32_t)CGEventGetIntegerValueField(event, kCGMouseEventButtonNumber);
            break;
        }
        case kCGEventScrollWheel:
            data.kind = 7;
            break;
        default:
            return event;
    }

    if (st->cb && st->cb(st->ctx, &data)) {
        return NULL;
    }
    return event;
}

void sh_tap_run_on_current_thread(
    ShTapCallback cb,
    void *ctx,
    ShTapReadyCallback ready_cb,
    void *ready_ctx
) {
    CGEventMask mask =
        CGEventMaskBit(kCGEventKeyDown) |
        CGEventMaskBit(kCGEventKeyUp) |
        CGEventMaskBit(kCGEventFlagsChanged) |
        CGEventMaskBit(kCGEventMouseMoved) |
        CGEventMaskBit(kCGEventLeftMouseDragged) |
        CGEventMaskBit(kCGEventRightMouseDragged) |
        CGEventMaskBit(kCGEventOtherMouseDragged) |
        CGEventMaskBit(kCGEventLeftMouseDown) |
        CGEventMaskBit(kCGEventLeftMouseUp) |
        CGEventMaskBit(kCGEventRightMouseDown) |
        CGEventMaskBit(kCGEventRightMouseUp) |
        CGEventMaskBit(kCGEventOtherMouseDown) |
        CGEventMaskBit(kCGEventOtherMouseUp) |
        CGEventMaskBit(kCGEventScrollWheel);

    ShTapState st = {
        .cb = cb,
        .ctx = ctx,
        .tap = NULL,
    };

    CFMachPortRef tap = CGEventTapCreate(
        kCGSessionEventTap,
        kCGHeadInsertEventTap,
        kCGEventTapOptionDefault,
        mask,
        sh_tap_callback,
        &st
    );
    if (!tap) {
        if (ready_cb) {
            ready_cb(ready_ctx, false, 0, "CGEventTapCreate failed (need Accessibility / Input Monitoring permission)");
        }
        return;
    }
    st.tap = tap;

    CFRunLoopSourceRef source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0);
    if (!source) {
        CFRelease(tap);
        if (ready_cb) {
            ready_cb(ready_ctx, false, 0, "CFMachPortCreateRunLoopSource failed");
        }
        return;
    }

    CFRunLoopRef rl = CFRunLoopGetCurrent();
    CFRetain(rl);
    CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
    CGEventTapEnable(tap, true);

    if (ready_cb) {
        ready_cb(ready_ctx, true, (uintptr_t)rl, NULL);
    }

    CFRunLoopRun();

    CGEventTapEnable(tap, false);
    CFRunLoopRemoveSource(rl, source, kCFRunLoopCommonModes);
    CFRelease(source);
    CFMachPortInvalidate(tap);
    CFRelease(tap);
    CFRelease(rl);
}

void sh_tap_stop(uintptr_t run_loop_ptr) {
    if (run_loop_ptr == 0) {
        return;
    }
    CFRunLoopRef rl = (CFRunLoopRef)run_loop_ptr;
    CFRunLoopStop(rl);
    CFRunLoopWakeUp(rl);
}

// Local Apple Vision OCR over a tightly-packed BGRA image.
// Returns a malloc'd UTF-8 JSON array of lines:
//   [[{"text":"...","x0":...,"y0":...,"x1":...,"y1":...}, ...], ...]
// Caller must free via `sh_free_cstr`.
char *sh_vision_ocr_bgra(const uint8_t *bgra, uint32_t w, uint32_t h) {
    if (!bgra || w == 0 || h == 0) {
        return NULL;
    }
    @autoreleasepool {
        size_t bytes_per_row = (size_t)w * 4;
        size_t total = bytes_per_row * (size_t)h;
        CFDataRef data = CFDataCreate(kCFAllocatorDefault, bgra, (CFIndex)total);
        if (!data) {
            return NULL;
        }
        CGDataProviderRef provider = CGDataProviderCreateWithCFData(data);
        CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
        CGBitmapInfo info = kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst;
        CGImageRef img = CGImageCreate(w, h, 8, 32, bytes_per_row, cs, info, provider, NULL, false, kCGRenderingIntentDefault);
        CGColorSpaceRelease(cs);
        CGDataProviderRelease(provider);
        CFRelease(data);
        if (!img) {
            return NULL;
        }

        static NSLock *ocrLock = nil;
        static dispatch_once_t onceToken;
        dispatch_once(&onceToken, ^{
            ocrLock = [[NSLock alloc] init];
        });

        VNRecognizeTextRequest *req = [[VNRecognizeTextRequest alloc] init];
        req.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
        req.usesLanguageCorrection = NO;
        req.recognitionLanguages = @[@"zh-Hans", @"en-US"];

        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:img options:@{}];
        NSError *err = nil;
        // Serialize Vision calls so concurrent OCR threads never contend in Apple's ANE/e5rt runtime.
        [ocrLock lock];
        BOOL ok = [handler performRequests:@[req] error:&err];
        [ocrLock unlock];
        CGImageRelease(img);
        if (!ok || !req.results) {
            return NULL;
        }

        NSMutableArray *lines = [NSMutableArray arrayWithCapacity:req.results.count];
        for (VNRecognizedTextObservation *obs in req.results) {
            VNRecognizedText *cand = [obs topCandidates:1].firstObject;
            NSString *str = cand.string;
            if (!cand || str.length == 0) {
                continue;
            }
            NSMutableArray *words = [NSMutableArray array];
            __block NSRange pendingRange = NSMakeRange(0, 0);
            [str enumerateSubstringsInRange:NSMakeRange(0, str.length)
                                    options:NSStringEnumerationByComposedCharacterSequences
                                 usingBlock:^(NSString *sub, NSRange subRange, NSRange enclosingRange, BOOL *stop) {
                (void)enclosingRange;
                (void)stop;
                if ([sub stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]].length == 0) {
                    return;
                }
                NSError *boxErr = nil;
                VNRectangleObservation *box = [cand boundingBoxForRange:subRange error:&boxErr];
                CGRect r = box ? box.boundingBox : obs.boundingBox;
                double x0 = (double)r.origin.x * (double)w;
                double x1 = (double)(r.origin.x + r.size.width) * (double)w;
                double y0 = (1.0 - (double)(r.origin.y + r.size.height)) * (double)h;
                double y1 = (1.0 - (double)r.origin.y) * (double)h;
                [words addObject:@{
                    @"text": sub,
                    @"x0": @(x0),
                    @"y0": @(y0),
                    @"x1": @(x1),
                    @"y1": @(y1),
                }];
                (void)pendingRange;
            }];
            if (words.count > 0) {
                [lines addObject:words];
            }
        }

        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:lines options:0 error:nil];
        if (!jsonData) {
            return NULL;
        }
        char *out = (char *)malloc(jsonData.length + 1);
        if (!out) {
            return NULL;
        }
        memcpy(out, jsonData.bytes, jsonData.length);
        out[jsonData.length] = '\0';
        return out;
    }
}

void sh_free_cstr(char *ptr) {
    if (ptr) {
        free(ptr);
    }
}
