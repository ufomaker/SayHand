#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreText/CoreText.h>
#import <Foundation/Foundation.h>
#import <QuartzCore/QuartzCore.h>
#import <WebKit/WebKit.h>
#import <os/lock.h>
#import <stdatomic.h>
#import <stdbool.h>
#import <stdint.h>
#import <stdio.h>
#import <string.h>

extern void sh_register_excluded_window(uint32_t window_id, bool excluded);
extern void sh_refresh_capture_filters(void);

// ---------------------------------------------------------------------------
// Coordinate & Main-Queue Helpers
// ---------------------------------------------------------------------------

static CGFloat sh_primary_height(void) {
    CGRect b = CGDisplayBounds(CGMainDisplayID());
    return b.size.height > 0 ? b.size.height : 1080.0;
}

static NSRect sh_cg_to_cocoa_rect(CGFloat x, CGFloat y, CGFloat w, CGFloat h) {
    CGFloat ph = sh_primary_height();
    return NSMakeRect(x, ph - y - h, w, h);
}

static CGPoint sh_cocoa_to_cg_point(NSPoint p) {
    CGFloat ph = sh_primary_height();
    return CGPointMake(p.x, ph - p.y);
}

static void sh_on_main(dispatch_block_t block) {
    if ([NSThread isMainThread]) {
        block();
    } else {
        dispatch_async(dispatch_get_main_queue(), block);
    }
}

static void sh_copy_cstr(const char *src, char *buf, size_t cap) {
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

static void sh_copy_nsstring(NSString *s, char *buf, size_t cap) {
    if (!buf || cap == 0) {
        return;
    }
    if (!s || s.length == 0) {
        buf[0] = '\0';
        return;
    }
    sh_copy_cstr([s UTF8String], buf, cap);
}

// ---------------------------------------------------------------------------
// Screen Cache (main-thread updated, safe to read from any thread)
// ---------------------------------------------------------------------------

typedef struct {
    NSRect frame;
    int32_t top_inset;
} ShCachedScreen;

static os_unfair_lock g_screen_lock = OS_UNFAIR_LOCK_INIT;
static ShCachedScreen g_cached_screens[16];
static size_t g_cached_screen_count = 0;
static int32_t g_cached_main_inset = 0;
static bool g_screen_observer_installed = false;

static int32_t sh_compute_screen_top_inset(NSScreen *s) {
    if (!s) return 0;
    CGFloat menuBar = (s.frame.origin.y + s.frame.size.height) - (s.visibleFrame.origin.y + s.visibleFrame.size.height);
    if (menuBar < 0) menuBar = 0;
    CGFloat safeTop = 0;
    if (@available(macOS 12.0, *)) {
        safeTop = s.safeAreaInsets.top;
        if (safeTop < 0) safeTop = 0;
    }
    CGFloat best = MAX(menuBar, safeTop);
    return best > 0 ? (int32_t)llround(best) : 0;
}

static void sh_refresh_screen_cache_on_main(void) {
    if (![NSThread isMainThread]) return;
    NSArray<NSScreen *> *screens = [NSScreen screens];
    ShCachedScreen buf[16];
    size_t n = 0;
    for (NSScreen *s in screens) {
        if (n >= 16) break;
        buf[n].frame = s.frame;
        buf[n].top_inset = sh_compute_screen_top_inset(s);
        n++;
    }
    NSScreen *main = [NSScreen mainScreen];
    int32_t mainInset = sh_compute_screen_top_inset(main);

    os_unfair_lock_lock(&g_screen_lock);
    g_cached_screen_count = n;
    for (size_t i = 0; i < n; i++) {
        g_cached_screens[i] = buf[i];
    }
    g_cached_main_inset = mainInset;
    os_unfair_lock_unlock(&g_screen_lock);
}

static void sh_install_screen_observer_on_main(void) {
    if (![NSThread isMainThread] || g_screen_observer_installed) return;
    g_screen_observer_installed = true;
    sh_refresh_screen_cache_on_main();
    [[NSNotificationCenter defaultCenter] addObserverForName:NSApplicationDidChangeScreenParametersNotification
                                                      object:nil
                                                       queue:[NSOperationQueue mainQueue]
                                                  usingBlock:^(NSNotification *note) {
                                                      (void)note;
                                                      sh_refresh_screen_cache_on_main();
                                                  }];
}

// ---------------------------------------------------------------------------
// Application Lifecycle, Clipboard, Alerts, Screen Insets
// ---------------------------------------------------------------------------

void sh_ui_ensure_app(void) {
    static dispatch_once_t onceToken;
    dispatch_block_t setup = ^{
        dispatch_once(&onceToken, ^{
            NSApplication *app = [NSApplication sharedApplication];
            [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
            if (!app.mainMenu) {
                NSMenu *mainMenu = [[NSMenu alloc] init];
                NSMenuItem *appItem = [[NSMenuItem alloc] init];
                NSMenu *appMenu = [[NSMenu alloc] initWithTitle:@"SayHand"];
                [appMenu addItemWithTitle:@"Quit SayHand" action:@selector(terminate:) keyEquivalent:@"q"];
                appItem.submenu = appMenu;
                [mainMenu addItem:appItem];

                // Hidden Edit menu enables Cmd+C/V/X/A/Z in WKWebView and NSTextView.
                NSMenuItem *editItem = [[NSMenuItem alloc] init];
                NSMenu *editMenu = [[NSMenu alloc] initWithTitle:@"Edit"];
                [editMenu addItemWithTitle:@"Undo" action:@selector(undo:) keyEquivalent:@"z"];
                [editMenu addItemWithTitle:@"Redo" action:@selector(redo:) keyEquivalent:@"Z"];
                [editMenu addItem:[NSMenuItem separatorItem]];
                [editMenu addItemWithTitle:@"Cut" action:@selector(cut:) keyEquivalent:@"x"];
                [editMenu addItemWithTitle:@"Copy" action:@selector(copy:) keyEquivalent:@"c"];
                [editMenu addItemWithTitle:@"Paste" action:@selector(paste:) keyEquivalent:@"v"];
                [editMenu addItemWithTitle:@"Select All" action:@selector(selectAll:) keyEquivalent:@"a"];
                editItem.submenu = editMenu;
                [mainMenu addItem:editItem];

                app.mainMenu = mainMenu;
            }
            [app finishLaunching];
            sh_install_screen_observer_on_main();
        });
    };
    if ([NSThread isMainThread]) {
        setup();
    } else {
        dispatch_async(dispatch_get_main_queue(), setup);
    }
}

void sh_ui_run_loop(void) {
    @autoreleasepool {
        sh_ui_ensure_app();
        [[NSApplication sharedApplication] run];
    }
}

void sh_ui_stop_loop(void) {
    sh_on_main(^{
        NSApplication *app = [NSApplication sharedApplication];
        [app stop:nil];
        // Post a synthetic event so [NSApp run] wakes immediately.
        NSEvent *ev = [NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                         location:NSZeroPoint
                                    modifierFlags:0
                                        timestamp:0
                                     windowNumber:0
                                          context:nil
                                          subtype:0
                                            data1:0
                                            data2:0];
        [app postEvent:ev atStart:YES];
    });
}

void sh_ui_pump_once(void) {
    if (![NSThread isMainThread]) {
        return;
    }
    @autoreleasepool {
        NSApplication *app = [NSApplication sharedApplication];
        NSEvent *ev;
        while ((ev = [app nextEventMatchingMask:NSEventMaskAny
                                      untilDate:[NSDate dateWithTimeIntervalSinceNow:0.005]
                                         inMode:NSDefaultRunLoopMode
                                        dequeue:YES]) != nil) {
            [app sendEvent:ev];
        }
        [app updateWindows];
        [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.005]];
    }
}

int32_t sh_display_top_inset(int32_t cg_x, int32_t cg_y) {
    if ([NSThread isMainThread]) {
        sh_install_screen_observer_on_main();
        os_unfair_lock_lock(&g_screen_lock);
        bool empty = (g_cached_screen_count == 0);
        os_unfair_lock_unlock(&g_screen_lock);
        if (empty) {
            sh_refresh_screen_cache_on_main();
        }
    }
    NSPoint p = NSMakePoint((CGFloat)cg_x, sh_primary_height() - (CGFloat)cg_y);
    os_unfair_lock_lock(&g_screen_lock);
    for (size_t i = 0; i < g_cached_screen_count; i++) {
        if (NSPointInRect(p, g_cached_screens[i].frame)) {
            int32_t inset = g_cached_screens[i].top_inset;
            os_unfair_lock_unlock(&g_screen_lock);
            return inset;
        }
    }
    int32_t fallback = g_cached_main_inset;
    os_unfair_lock_unlock(&g_screen_lock);
    return fallback;
}

void sh_ui_alert(const char *msg) {
    if (!msg) {
        return;
    }
    NSString *s = [NSString stringWithUTF8String:msg] ?: @"";
    sh_on_main(^{
        @autoreleasepool {
            sh_ui_ensure_app();
            NSAlert *alert = [[NSAlert alloc] init];
            alert.messageText = @"SayHand";
            alert.informativeText = s;
            [alert addButtonWithTitle:@"OK"];
            [alert runModal];
        }
    });
}

void sh_ui_open_url(const char *url_utf8) {
    @autoreleasepool {
        if (!url_utf8 || url_utf8[0] == '\0') {
            return;
        }
        NSString *s = [NSString stringWithUTF8String:url_utf8];
        NSURL *url = s ? [NSURL URLWithString:s] : nil;
        if (url) {
            [[NSWorkspace sharedWorkspace] openURL:url];
        }
    }
}

bool sh_clipboard_read(char *buf, size_t cap) {
    @autoreleasepool {
        if (buf && cap > 0) {
            buf[0] = '\0';
        }
        NSString *s = [[NSPasteboard generalPasteboard] stringForType:NSPasteboardTypeString];
        if (!s || s.length == 0) {
            return false;
        }
        NSString *trimmed = [s stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
        sh_copy_nsstring(trimmed, buf, cap);
        return trimmed.length > 0;
    }
}

bool sh_clipboard_write(const char *utf8) {
    @autoreleasepool {
        if (!utf8) {
            return false;
        }
        NSString *s = [NSString stringWithUTF8String:utf8];
        if (!s) {
            return false;
        }
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb setString:s forType:NSPasteboardTypeString];
    }
}

// ---------------------------------------------------------------------------
// CoreGraphics + CoreText 2D Renderer (thread-safe)
// ---------------------------------------------------------------------------

typedef struct {
    int32_t kind;       // 1=Stroke, 2=Fill, 3=Text, 4=Writing
    float x0, y0, x1, y1;
    float width;
    uint8_t r, g, b;
    float alpha;
    bool ellipse;
    float font;
    float pad_x, pad_y;
    bool center;
    bool has_plate;
    uint8_t plate_r, plate_g, plate_b;
    float shown;
    float soft;
    float dot;
    const float *points; // x, y pairs
    size_t point_count;
    const char *text;
} ShDrawCmd;

static CTFontRef sh_ui_font(CGFloat size) {
    if (size < 1.0) {
        size = 1.0;
    }
    CTFontRef font = CTFontCreateWithName(CFSTR("PingFangSC-Medium"), size, NULL);
    if (!font) {
        font = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, size, CFSTR("zh-Hans"));
    }
    if (!font) {
        font = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, size, NULL);
    }
    return font;
}

static NSAttributedString *sh_attr_string(NSString *text, CGFloat font_size, CGColorRef color, bool center) {
    CTFontRef font = sh_ui_font(font_size);
    CTTextAlignment align = center ? kCTTextAlignmentCenter : kCTTextAlignmentLeft;
    CTLineBreakMode mode = kCTLineBreakByWordWrapping;
    CTParagraphStyleSetting settings[] = {
        {kCTParagraphStyleSpecifierAlignment, sizeof(align), &align},
        {kCTParagraphStyleSpecifierLineBreakMode, sizeof(mode), &mode},
    };
    CTParagraphStyleRef pstyle = CTParagraphStyleCreate(settings, 2);
    NSMutableDictionary *attrs = [NSMutableDictionary dictionary];
    attrs[(__bridge NSString *)kCTFontAttributeName] = (__bridge id)font;
    attrs[(__bridge NSString *)kCTParagraphStyleAttributeName] = (__bridge id)pstyle;
    if (color) {
        attrs[(__bridge NSString *)kCTForegroundColorAttributeName] = (__bridge id)color;
    }
    NSAttributedString *as = [[NSAttributedString alloc] initWithString:text ?: @"" attributes:attrs];
    CFRelease(pstyle);
    CFRelease(font);
    return as;
}

void sh_text_measure(const char *utf8, float font_size, float max_w, float *out_w, float *out_h) {
    @autoreleasepool {
        if (!utf8 || utf8[0] == '\0') {
            if (out_w) *out_w = 0.0f;
            if (out_h) *out_h = 0.0f;
            return;
        }
        NSString *s = [NSString stringWithUTF8String:utf8];
        if (!s || s.length == 0) {
            if (out_w) *out_w = 0.0f;
            if (out_h) *out_h = 0.0f;
            return;
        }
        CGFloat mw = max_w > 1.0f ? (CGFloat)max_w : 1.0f;
        NSAttributedString *as = sh_attr_string(s, (CGFloat)font_size, NULL, false);
        CTFramesetterRef fs = CTFramesetterCreateWithAttributedString((__bridge CFAttributedStringRef)as);
        CFRange fit = CFRangeMake(0, 0);
        CGSize sz = CTFramesetterSuggestFrameSizeWithConstraints(
            fs,
            CFRangeMake(0, (CFIndex)as.length),
            NULL,
            CGSizeMake(mw, 1e5),
            &fit
        );
        CFRelease(fs);
        if (out_w) {
            *out_w = (float)ceil(MIN(sz.width, mw));
        }
        if (out_h) {
            *out_h = (float)ceil(MAX(sz.height, (CGFloat)font_size * 1.1));
        }
    }
}

static CGColorRef sh_cg_color(uint8_t r, uint8_t g, uint8_t b, CGFloat a) {
    CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
    CGFloat comps[4] = {(CGFloat)r / 255.0, (CGFloat)g / 255.0, (CGFloat)b / 255.0, a};
    CGColorRef c = CGColorCreate(cs, comps);
    CGColorSpaceRelease(cs);
    return c;
}

static void sh_fill_round_rect(CGContextRef ctx, CGRect rect, CGFloat radius) {
    CGFloat maxR = MIN(rect.size.width, rect.size.height) * 0.5;
    CGFloat r = MIN(MAX(radius, 0.0), maxR);
    CGPathRef p = CGPathCreateWithRoundedRect(rect, r, r, NULL);
    CGContextAddPath(ctx, p);
    CGContextFillPath(ctx);
    CGPathRelease(p);
}

static void sh_draw_text_block(
    CGContextRef ctx,
    NSAttributedString *as,
    CGRect top_down_rect,
    CGFloat buf_height,
    CGFloat origin_y
) {
    // Convert the text rect from our top-down world coords into bottom-up CGBitmapContext coords.
    CGFloat local_y = (origin_y + buf_height) - (top_down_rect.origin.y + top_down_rect.size.height);
    CGRect bu_rect = CGRectMake(top_down_rect.origin.x, local_y, top_down_rect.size.width, top_down_rect.size.height);

    CGContextSaveGState(ctx);
    // Undo our top-down vertical flip so CoreText glyphs draw right-side up.
    CGContextTranslateCTM(ctx, 0.0, origin_y + buf_height);
    CGContextScaleCTM(ctx, 1.0, -1.0);
    // Reapply only origin_y shift since bu_rect already uses world X.
    CGContextTranslateCTM(ctx, 0.0, 0.0);
    CGContextSetTextMatrix(ctx, CGAffineTransformIdentity);

    CTFramesetterRef fs = CTFramesetterCreateWithAttributedString((__bridge CFAttributedStringRef)as);
    CGMutablePathRef path = CGPathCreateMutable();
    CGPathAddRect(path, NULL, CGRectMake(bu_rect.origin.x, bu_rect.origin.y, MAX(bu_rect.size.width, 1.0), MAX(bu_rect.size.height, 1.0)));
    CTFrameRef frame = CTFramesetterCreateFrame(fs, CFRangeMake(0, (CFIndex)as.length), path, NULL);
    CTFrameDraw(frame, ctx);
    CFRelease(frame);
    CGPathRelease(path);
    CFRelease(fs);
    CGContextRestoreGState(ctx);
}

bool sh_render_draws(
    const ShDrawCmd *cmds,
    size_t count,
    float origin_x,
    float origin_y,
    uint32_t w,
    uint32_t h,
    uint8_t *out_bgra
) {
    @autoreleasepool {
        if (!out_bgra || w == 0 || h == 0) {
            return false;
        }
        size_t bytes = (size_t)w * (size_t)h * 4;
        memset(out_bgra, 0, bytes);
        if (!cmds || count == 0) {
            return true;
        }
        CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
        CGBitmapInfo info = kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little;
        CGContextRef ctx = CGBitmapContextCreate(out_bgra, w, h, 8, (size_t)w * 4, cs, info);
        CGColorSpaceRelease(cs);
        if (!ctx) {
            return false;
        }
        CGContextSetAllowsAntialiasing(ctx, true);
        CGContextSetShouldAntialias(ctx, true);
        CGContextSetAllowsFontSmoothing(ctx, false);
        CGContextSetLineCap(ctx, kCGLineCapRound);
        CGContextSetLineJoin(ctx, kCGLineJoinRound);

        // Top-down world coordinate transform matching Direct2D's `translation(-origin_x, -origin_y)`.
        CGContextTranslateCTM(ctx, -origin_x, (CGFloat)h + origin_y);
        CGContextScaleCTM(ctx, 1.0, -1.0);

        for (size_t i = 0; i < count; i++) {
            const ShDrawCmd *d = &cmds[i];
            if (d->kind == 1 && d->points && d->point_count > 1) {
                // Stroke
                CGMutablePathRef path = CGPathCreateMutable();
                CGPathMoveToPoint(path, NULL, d->points[0], d->points[1]);
                for (size_t p = 1; p < d->point_count; p++) {
                    CGPathAddLineToPoint(path, NULL, d->points[p * 2], d->points[p * 2 + 1]);
                }
                CGColorRef shade = sh_cg_color(0, 0, 0, 0.22 * d->alpha);
                CGContextSetStrokeColorWithColor(ctx, shade);
                CGContextSetLineWidth(ctx, d->width + 2.5);
                CGContextAddPath(ctx, path);
                CGContextStrokePath(ctx);
                CGColorRelease(shade);

                CGColorRef col = sh_cg_color(d->r, d->g, d->b, d->alpha);
                CGContextSetStrokeColorWithColor(ctx, col);
                CGContextSetLineWidth(ctx, d->width);
                CGContextAddPath(ctx, path);
                CGContextStrokePath(ctx);
                CGColorRelease(col);
                CGPathRelease(path);
            } else if (d->kind == 2) {
                // Fill
                CGRect rect = CGRectMake(d->x0, d->y0, d->x1 - d->x0, d->y1 - d->y0);
                CGColorRef col = sh_cg_color(d->r, d->g, d->b, 0.94 * d->alpha);
                CGContextSetFillColorWithColor(ctx, col);
                if (d->ellipse) {
                    CGContextFillEllipseInRect(ctx, rect);
                } else {
                    CGContextFillRect(ctx, rect);
                }
                CGColorRelease(col);
            } else if (d->kind == 3) {
                // Text (or solid rounded plate when text is empty)
                if (d->has_plate) {
                    CGRect prect = CGRectMake(d->x0, d->y0, d->x1 - d->x0, d->y1 - d->y0);
                    CGFloat radius = MIN(d->pad_y * 1.4, prect.size.height * 0.5);
                    CGColorRef pcol = sh_cg_color(d->plate_r, d->plate_g, d->plate_b, 0.95 * d->alpha);
                    CGContextSetFillColorWithColor(ctx, pcol);
                    sh_fill_round_rect(ctx, prect, radius);
                    CGColorRelease(pcol);
                }
                if (!d->text || d->text[0] == '\0') {
                    continue;
                }
                NSString *txt = [NSString stringWithUTF8String:d->text];
                if (!txt || txt.length == 0) {
                    continue;
                }
                CGFloat tw = MAX((CGFloat)(d->x1 - d->x0) - 2.0 * d->pad_x + 1.0, 1.0);
                CGFloat th = MAX((CGFloat)(d->y1 - d->y0) - 2.0 * d->pad_y + d->font * 0.6, d->font * 1.4);
                CGFloat tx = d->x0 + d->pad_x;
                CGFloat ty = d->y0 + d->pad_y;

                if (!d->has_plate && !d->center) {
                    double bright = 0.299 * d->r + 0.587 * d->g + 0.114 * d->b;
                    uint8_t er = bright > 110.0 ? 0 : 255;
                    CGColorRef ecol = sh_cg_color(er, er, er, 0.5 * d->alpha);
                    NSAttributedString *eas = sh_attr_string(txt, d->font, ecol, false);
                    CGFloat dd = MAX(d->font / 14.0, 1.0);
                    const CGFloat off[8][2] = {
                        {-dd, 0}, {dd, 0}, {0, -dd}, {0, dd},
                        {-dd, -dd}, {dd, dd}, {-dd, dd}, {dd, -dd}
                    };
                    for (int k = 0; k < 8; k++) {
                        sh_draw_text_block(ctx, eas, CGRectMake(tx + off[k][0], ty + off[k][1], tw, th), (CGFloat)h, origin_y);
                    }
                    CGColorRelease(ecol);
                }
                CGColorRef col = sh_cg_color(d->r, d->g, d->b, d->alpha);
                NSAttributedString *as = sh_attr_string(txt, d->font, col, d->center);
                sh_draw_text_block(ctx, as, CGRectMake(tx, ty, tw, th), (CGFloat)h, origin_y);
                CGColorRelease(col);
            } else if (d->kind == 4) {
                // Writing (progressive reveal + trailing dot)
                if (d->has_plate) {
                    CGRect prect = CGRectMake(d->x0, d->y0, d->x1 - d->x0, d->y1 - d->y0);
                    CGFloat radius = MIN(d->pad_y * 1.4, prect.size.height * 0.5);
                    CGColorRef pcol = sh_cg_color(d->plate_r, d->plate_g, d->plate_b, 0.95 * d->alpha);
                    CGContextSetFillColorWithColor(ctx, pcol);
                    sh_fill_round_rect(ctx, prect, radius);
                    CGColorRelease(pcol);
                }
                if (!d->text || d->text[0] == '\0') {
                    continue;
                }
                NSString *txt = [NSString stringWithUTF8String:d->text];
                if (!txt || txt.length == 0) {
                    continue;
                }
                CGFloat tw = MAX((CGFloat)(d->x1 - d->x0) - 2.0 * d->pad_x + 1.0, 1.0);
                CGFloat th = MAX((CGFloat)(d->y1 - d->y0) - 2.0 * d->pad_y + d->font * 0.6, d->font * 1.4);
                CGFloat tx = d->x0 + d->pad_x;
                CGFloat ty = d->y0 + d->pad_y;

                CGColorRef baseCol = sh_cg_color(d->r, d->g, d->b, d->alpha);
                NSMutableAttributedString *mas = [[NSMutableAttributedString alloc] initWithAttributedString:sh_attr_string(txt, d->font, baseCol, false)];
                CGFloat soft = d->soft > 0.001 ? d->soft : 1.0;
                NSUInteger idx = 0;
                NSUInteger charIdx = 0;
                while (idx < txt.length) {
                    NSRange range = [txt rangeOfComposedCharacterSequenceAtIndex:idx];
                    CGFloat there = (d->shown - (CGFloat)charIdx) / soft;
                    if (there < 0.0) there = 0.0;
                    if (there > 1.0) there = 1.0;
                    if (there < 1.0) {
                        CGColorRef fcol = sh_cg_color(d->r, d->g, d->b, there * d->alpha);
                        [mas addAttribute:(__bridge NSString *)kCTForegroundColorAttributeName value:(__bridge id)fcol range:range];
                        CGColorRelease(fcol);
                    }
                    idx = NSMaxRange(range);
                    charIdx++;
                }
                sh_draw_text_block(ctx, mas, CGRectMake(tx, ty, tw, th), (CGFloat)h, origin_y);
                CGColorRelease(baseCol);
            }
        }

        CGContextRelease(ctx);
        return true;
    }
}

// ---------------------------------------------------------------------------
// Transparent Floating Layer Window (Ball, Pointer, Overlay, Canvas, Pill)
// ---------------------------------------------------------------------------

typedef void (*ShWindowClickCb)(void *ctx, int32_t cg_x, int32_t cg_y, bool right_btn);
typedef void (*ShReleaseCtxCb)(void *ctx);

@interface ShLayerPanel : NSPanel
@end
@implementation ShLayerPanel
- (BOOL)canBecomeKeyWindow { return NO; }
- (BOOL)canBecomeMainWindow { return NO; }
@end

@interface ShLayerView : NSView {
@public
    ShWindowClickCb _cb;
    void *_ctx;
    NSData *_hit_data;
    uint32_t _hit_w;
    uint32_t _hit_h;
}
@end
@implementation ShLayerView
- (NSView *)hitTest:(NSPoint)point {
    if (!self.window || self.window.ignoresMouseEvents || self.hidden) {
        return nil;
    }
    NSPoint local = [self convertPoint:point fromView:self.superview];
    NSRect b = self.bounds;
    if (!NSPointInRect(local, b)) {
        return nil;
    }
    if (_hit_data && _hit_w > 0 && _hit_h > 0 && b.size.width > 0 && b.size.height > 0) {
        int px = (int)floor((local.x - b.origin.x) / b.size.width * _hit_w);
        int py = (int)floor((b.size.height - (local.y - b.origin.y)) / b.size.height * _hit_h);
        if (px >= 0 && py >= 0 && (uint32_t)px < _hit_w && (uint32_t)py < _hit_h) {
            size_t off = ((size_t)py * (size_t)_hit_w + (size_t)px) * 4 + 3;
            if (off < _hit_data.length) {
                const uint8_t *bytes = (const uint8_t *)_hit_data.bytes;
                if (bytes[off] < 8) {
                    return nil;
                }
            }
        }
    }
    return [super hitTest:point];
}
- (void)handleClick:(NSEvent *)event right:(bool)rightBtn {
    if (!_cb) {
        return;
    }
    NSPoint loc = [event locationInWindow];
    NSPoint screenPt = [self.window convertRectToScreen:NSMakeRect(loc.x, loc.y, 0, 0)].origin;
    CGPoint cg = sh_cocoa_to_cg_point(screenPt);
    _cb(_ctx, (int32_t)llround(cg.x), (int32_t)llround(cg.y), rightBtn);
}
- (void)mouseDown:(NSEvent *)event { [self handleClick:event right:false]; }
- (void)rightMouseDown:(NSEvent *)event { [self handleClick:event right:true]; }
@end

@interface ShLayerWindowHandle : NSObject {
@public
    ShLayerPanel *_panel;
    ShLayerView *_view;
    atomic_uint _window_id;
    atomic_bool _visible;
    bool _excluded;
    bool _above_status;
    NSString *_title;
    ShWindowClickCb _cb;
    ShReleaseCtxCb _release_cb;
    void *_ctx;
    atomic_bool _destroyed;
    // Latest-frame mailbox: prevents unbounded main-queue buildup and memory growth.
    os_unfair_lock _pending_lock;
    NSData *_pending_data;
    uint32_t _pending_w;
    uint32_t _pending_h;
    int32_t _pending_x;
    int32_t _pending_y;
    float _pending_alpha;
    bool _pending_has_frame;
    bool _pending_scheduled;
}
- (void)ensurePanelOnMain;
- (void)flushPendingOnMain;
@end

static CGColorSpaceRef sh_shared_srgb(void) {
    static CGColorSpaceRef cs = NULL;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (!cs) {
            cs = CGColorSpaceCreateDeviceRGB();
        }
    });
    return cs;
}

@implementation ShLayerWindowHandle
- (void)ensurePanelOnMain {
    if (_panel || atomic_load(&_destroyed)) {
        return;
    }
    sh_ui_ensure_app();
    ShLayerPanel *p = [[ShLayerPanel alloc]
        initWithContentRect:NSMakeRect(0, 0, 1, 1)
                  styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                    backing:NSBackingStoreBuffered
                      defer:NO];
    p.opaque = NO;
    p.backgroundColor = [NSColor clearColor];
    p.hasShadow = NO;
    p.hidesOnDeactivate = NO;
    p.ignoresMouseEvents = YES;
    p.level = _above_status ? (NSStatusWindowLevel + 1) : (NSFloatingWindowLevel + 1);
    p.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorStationary;
    p.sharingType = _excluded ? NSWindowSharingNone : NSWindowSharingReadOnly;
    if (_title) {
        p.title = _title;
    }
    ShLayerView *v = [[ShLayerView alloc] initWithFrame:NSMakeRect(0, 0, 1, 1)];
    v.wantsLayer = YES;
    v.layer.backgroundColor = [NSColor clearColor].CGColor;
    v->_cb = _cb;
    v->_ctx = _ctx;
    p.contentView = v;
    _panel = p;
    _view = v;
    uint32_t wid = (uint32_t)p.windowNumber;
    atomic_store(&_window_id, wid);
    if (_excluded && wid != 0) {
        sh_register_excluded_window(wid, true);
    }
}

- (void)flushPendingOnMain {
    NSData *copy = nil;
    uint32_t w = 0, h = 0;
    int32_t cg_x = 0, cg_y = 0;
    float alpha = 1.0f;
    bool has_frame = false;

    os_unfair_lock_lock(&_pending_lock);
    _pending_scheduled = false;
    if (_pending_has_frame && _pending_data) {
        copy = _pending_data;
        w = _pending_w;
        h = _pending_h;
        cg_x = _pending_x;
        cg_y = _pending_y;
        alpha = _pending_alpha;
        has_frame = true;
        _pending_data = nil;
        _pending_has_frame = false;
    }
    os_unfair_lock_unlock(&_pending_lock);

    if (!has_frame || atomic_load(&_destroyed)) {
        return;
    }

    @autoreleasepool {
        [self ensurePanelOnMain];
        if (!_panel || !_view) {
            return;
        }
        size_t expected = (size_t)w * (size_t)h * 4;
        if (copy.length < expected) {
            return;
        }
        CGColorSpaceRef cs = sh_shared_srgb();
        CGDataProviderRef prov = CGDataProviderCreateWithCFData((__bridge CFDataRef)copy);
        if (!prov) {
            return;
        }
        CGImageRef img = CGImageCreate(
            w, h, 8, 32, (size_t)w * 4, cs,
            kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little,
            prov, NULL, false, kCGRenderingIntentDefault
        );
        CGDataProviderRelease(prov);
        if (!img) {
            return;
        }
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        _view.layer.contents = (__bridge id)img;
        _view.layer.contentsScale = 1.0;
        [CATransaction commit];
        CGImageRelease(img);

        _view->_hit_data = copy;
        _view->_hit_w = w;
        _view->_hit_h = h;

        NSRect frame = sh_cg_to_cocoa_rect((CGFloat)cg_x, (CGFloat)cg_y, (CGFloat)w, (CGFloat)h);
        if (!NSEqualRects(_panel.frame, frame)) {
            [_panel setFrame:frame display:NO];
        }
        CGFloat clampedAlpha = MAX(0.0, MIN(1.0, (CGFloat)alpha));
        if (fabs(_panel.alphaValue - clampedAlpha) > 0.001) {
            _panel.alphaValue = clampedAlpha;
        }
        if (!atomic_load(&_visible)) {
            [_panel orderFrontRegardless];
            atomic_store(&_visible, true);
            uint32_t wid = (uint32_t)_panel.windowNumber;
            atomic_store(&_window_id, wid);
            if (_excluded) {
                sh_register_excluded_window(wid, true);
            }
        }
    }
}
@end

void *sh_layer_window_new(const char *title, bool excluded, bool above_status, ShWindowClickCb cb, ShReleaseCtxCb release_cb, void *ctx) {
    ShLayerWindowHandle *h = [[ShLayerWindowHandle alloc] init];
    h->_excluded = excluded;
    h->_above_status = above_status;
    h->_title = title ? [NSString stringWithUTF8String:title] : @"SayHand";
    h->_cb = cb;
    h->_release_cb = release_cb;
    h->_ctx = ctx;
    h->_pending_lock = OS_UNFAIR_LOCK_INIT;
    h->_pending_data = nil;
    h->_pending_has_frame = false;
    h->_pending_scheduled = false;
    atomic_store(&h->_window_id, 0);
    atomic_store(&h->_visible, false);
    atomic_store(&h->_destroyed, false);
    if ([NSThread isMainThread]) {
        [h ensurePanelOnMain];
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            [h ensurePanelOnMain];
        });
    }
    return (void *)CFBridgingRetain(h);
}

void sh_layer_window_set_clicks(void *ptr, bool take_clicks) {
    if (!ptr) return;
    ShLayerWindowHandle *h = (__bridge ShLayerWindowHandle *)ptr;
    sh_on_main(^{
        if (atomic_load(&h->_destroyed)) return;
        [h ensurePanelOnMain];
        h->_panel.ignoresMouseEvents = !take_clicks;
    });
}

void sh_layer_window_show(void *ptr, const uint8_t *bgra, uint32_t w, uint32_t h, int32_t cg_x, int32_t cg_y, float alpha) {
    if (!ptr || !bgra || w == 0 || h == 0) return;
    if ((size_t)w > SIZE_MAX / 4 || (size_t)w * 4 > SIZE_MAX / (size_t)h) return;
    size_t byte_len = (size_t)w * (size_t)h * 4;
    ShLayerWindowHandle *handle = (__bridge ShLayerWindowHandle *)ptr;
    if (atomic_load(&handle->_destroyed)) return;

    NSData *copy = [NSData dataWithBytes:bgra length:byte_len];
    if (!copy) return;

    bool should_schedule = false;
    os_unfair_lock_lock(&handle->_pending_lock);
    handle->_pending_data = copy;
    handle->_pending_w = w;
    handle->_pending_h = h;
    handle->_pending_x = cg_x;
    handle->_pending_y = cg_y;
    handle->_pending_alpha = alpha;
    handle->_pending_has_frame = true;
    if (!handle->_pending_scheduled) {
        handle->_pending_scheduled = true;
        should_schedule = true;
    }
    os_unfair_lock_unlock(&handle->_pending_lock);

    if ([NSThread isMainThread]) {
        [handle flushPendingOnMain];
    } else if (should_schedule) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [handle flushPendingOnMain];
        });
    }
}

void sh_layer_window_shift(void *ptr, int32_t cg_x, int32_t cg_y) {
    if (!ptr) return;
    ShLayerWindowHandle *h = (__bridge ShLayerWindowHandle *)ptr;
    if (atomic_load(&h->_destroyed)) return;
    os_unfair_lock_lock(&h->_pending_lock);
    if (h->_pending_has_frame) {
        h->_pending_x = cg_x;
        h->_pending_y = cg_y;
        os_unfair_lock_unlock(&h->_pending_lock);
        return;
    }
    os_unfair_lock_unlock(&h->_pending_lock);
    sh_on_main(^{
        if (atomic_load(&h->_destroyed) || !h->_panel) return;
        NSRect f = h->_panel.frame;
        NSRect next = sh_cg_to_cocoa_rect((CGFloat)cg_x, (CGFloat)cg_y, f.size.width, f.size.height);
        if (!NSEqualPoints(f.origin, next.origin)) {
            [h->_panel setFrameOrigin:next.origin];
        }
    });
}

void sh_layer_window_hide(void *ptr) {
    if (!ptr) return;
    ShLayerWindowHandle *h = (__bridge ShLayerWindowHandle *)ptr;
    os_unfair_lock_lock(&h->_pending_lock);
    h->_pending_data = nil;
    h->_pending_has_frame = false;
    os_unfair_lock_unlock(&h->_pending_lock);
    sh_on_main(^{
        if (atomic_load(&h->_destroyed) || !h->_panel) return;
        [h->_panel orderOut:nil];
        atomic_store(&h->_visible, false);
    });
}

uint32_t sh_layer_window_id(void *ptr) {
    if (!ptr) return 0;
    ShLayerWindowHandle *h = (__bridge ShLayerWindowHandle *)ptr;
    return atomic_load(&h->_window_id);
}

bool sh_layer_window_is_visible(void *ptr) {
    if (!ptr) return false;
    ShLayerWindowHandle *h = (__bridge ShLayerWindowHandle *)ptr;
    return atomic_load(&h->_visible);
}

void sh_layer_window_destroy(void *ptr) {
    if (!ptr) return;
    ShLayerWindowHandle *h = (__bridge ShLayerWindowHandle *)ptr;
    atomic_store(&h->_destroyed, true);
    os_unfair_lock_lock(&h->_pending_lock);
    h->_pending_data = nil;
    h->_pending_has_frame = false;
    os_unfair_lock_unlock(&h->_pending_lock);
    uint32_t wid = atomic_load(&h->_window_id);
    if (h->_excluded && wid != 0) {
        sh_register_excluded_window(wid, false);
    }
    sh_on_main(^{
        ShReleaseCtxCb rel = h->_release_cb;
        void *ctx = h->_ctx;
        h->_cb = NULL;
        h->_release_cb = NULL;
        h->_ctx = NULL;
        if (h->_view) {
            h->_view->_cb = NULL;
            h->_view->_ctx = NULL;
            h->_view->_hit_data = nil;
        }
        if (h->_panel) {
            [h->_panel orderOut:nil];
            [h->_panel close];
            h->_panel = nil;
        }
        h->_view = nil;
        atomic_store(&h->_visible, false);
        if (rel && ctx) {
            rel(ctx);
        }
        (void)CFBridgingRelease(ptr);
    });
}

// ---------------------------------------------------------------------------
// Borderless IME-Compatible TypeBox (NSTextView inside NSPanel)
// ---------------------------------------------------------------------------

typedef void (*ShTypeRoomCb)(void *ctx, bool long_mode, uint32_t rows, int32_t row_h);
typedef void (*ShTypeDoneCb)(void *ctx, const char *utf8_or_null);

@interface ShTypePanel : NSPanel
@end
@implementation ShTypePanel
- (BOOL)canBecomeKeyWindow { return YES; }
- (BOOL)canBecomeMainWindow { return NO; }
@end

@interface ShTypeTextView : NSTextView {
@public
    NSString *_hint;
    void (^_onSubmit)(NSString *);
    void (^_onCancel)(void);
}
@end
@implementation ShTypeTextView
- (void)drawRect:(NSRect)dirtyRect {
    [super drawRect:dirtyRect];
    if (self.string.length == 0 && !self.hasMarkedText && _hint.length > 0) {
        NSDictionary *attrs = @{
            NSFontAttributeName: self.font ?: [NSFont systemFontOfSize:14.0],
            NSForegroundColorAttributeName: [NSColor colorWithSRGBRed:0x8A/255.0 green:0x8D/255.0 blue:0x96/255.0 alpha:1.0],
        };
        [_hint drawAtPoint:NSMakePoint(0, 0) withAttributes:attrs];
    }
}
- (void)keyDown:(NSEvent *)event {
    // Let Chinese/Japanese/Korean IME consume Return/Escape/Space/Arrows while composing.
    if ([self hasMarkedText]) {
        [super keyDown:event];
        return;
    }
    unsigned short kc = event.keyCode;
    if (kc == 53) { // Escape
        if (_onCancel) _onCancel();
        return;
    }
    if (kc == 36 || kc == 76) { // Return / Enter
        BOOL shift = (event.modifierFlags & NSEventModifierFlagShift) != 0;
        if (!shift) {
            NSString *trimmed = [self.string stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
            if (trimmed.length > 0 && _onSubmit) {
                _onSubmit(trimmed);
            }
            return;
        }
    }
    [super keyDown:event];
}
@end

@interface ShTypeBoxHandle : NSObject <NSTextViewDelegate, NSWindowDelegate> {
@public
    ShTypePanel *_panel;
    NSScrollView *_scroll;
    ShTypeTextView *_tv;
    int32_t _short_w;
    int32_t _long_w;
    uint32_t _max_rows;
    int32_t _row_h;
    bool _is_long;
    uint32_t _rows;
    pid_t _prev_pid;
    atomic_bool _done;
    ShTypeRoomCb _room_cb;
    ShTypeDoneCb _done_cb;
    ShReleaseCtxCb _release_cb;
    void *_ctx;
}
- (void)finishWith:(NSString *)textOrNil;
@end

@implementation ShTypeBoxHandle
- (void)finishWith:(NSString *)textOrNil {
    if (atomic_exchange(&_done, true)) {
        return;
    }
    uint32_t wid = _panel ? (uint32_t)_panel.windowNumber : 0;
    if (wid != 0) {
        sh_register_excluded_window(wid, false);
    }
    if (_panel) {
        [_panel orderOut:nil];
        [_panel close];
        _panel = nil;
    }
    if (_prev_pid > 0 && _prev_pid != getpid()) {
        NSRunningApplication *prev = [NSRunningApplication runningApplicationWithProcessIdentifier:_prev_pid];
        [prev activateWithOptions:0];
    }
    if (_done_cb) {
        _done_cb(_ctx, textOrNil ? [textOrNil UTF8String] : NULL);
    }
}

- (void)textDidChange:(NSNotification *)notification {
    (void)notification;
    [_tv setNeedsDisplay:YES];
    NSString *s = _tv.string ?: @"";
    BOOL hasNewline = [s containsString:@"\n"];
    CGFloat widest = 0.0;
    NSDictionary *attrs = @{NSFontAttributeName: _tv.font ?: [NSFont systemFontOfSize:14.0]};
    for (NSString *line in [s componentsSeparatedByString:@"\n"]) {
        CGFloat w = [line sizeWithAttributes:attrs].width;
        if (w > widest) widest = w;
    }
    bool wantLong = hasNewline || (widest > (CGFloat)_short_w * (_is_long ? 0.45 : 0.67));
    bool changedLong = (wantLong != _is_long);
    if (changedLong) {
        _is_long = wantLong;
        int32_t w = _is_long ? _long_w : _short_w;
        [_scroll setFrameSize:NSMakeSize(w, _scroll.frame.size.height)];
        [_tv setFrameSize:NSMakeSize(w, _tv.frame.size.height)];
    }
    [_tv.layoutManager ensureLayoutForTextContainer:_tv.textContainer];
    NSRect used = [_tv.layoutManager usedRectForTextContainer:_tv.textContainer];
    uint32_t lines = (uint32_t)MAX(1.0, ceil(used.size.height / MAX((CGFloat)_row_h, 1.0)));
    uint32_t nextRows = MIN(MAX(lines, 1u), _max_rows);
    if (nextRows != _rows || changedLong) {
        _rows = nextRows;
    }
    if (_room_cb) {
        _room_cb(_ctx, _is_long, nextRows, _row_h);
    }
}

- (void)windowDidResignKey:(NSNotification *)notification {
    (void)notification;
    [self finishWith:nil];
}
@end

static pid_t sh_current_top_pid(void) {
    CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID);
    if (!list) return 0;
    pid_t found = 0;
    CFIndex n = CFArrayGetCount(list);
    for (CFIndex i = 0; i < n; i++) {
        NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(list, i);
        NSNumber *layer = info[(__bridge NSString *)kCGWindowLayer];
        if (!layer || [layer intValue] != 0) continue;
        NSNumber *pid = info[(__bridge NSString *)kCGWindowOwnerPID];
        if (pid && [pid intValue] != getpid()) {
            found = (pid_t)[pid intValue];
            break;
        }
    }
    CFRelease(list);
    return found;
}

void *sh_typebox_open(
    int32_t cg_x,
    int32_t cg_y,
    int32_t short_w,
    int32_t long_w,
    uint32_t max_rows,
    float font_size,
    const char *hint,
    ShTypeRoomCb room_cb,
    ShTypeDoneCb done_cb,
    ShReleaseCtxCb release_cb,
    void *ctx,
    int32_t *out_row_h
) {
    int32_t est_row_h = (int32_t)ceil(MAX(font_size, 10.0f) * 1.38f);
    if (out_row_h) {
        *out_row_h = est_row_h;
    }
    ShTypeBoxHandle *h = [[ShTypeBoxHandle alloc] init];
    h->_short_w = MAX(short_w, 40);
    h->_long_w = MAX(long_w, h->_short_w);
    h->_max_rows = MAX(max_rows, 1u);
    h->_row_h = est_row_h;
    h->_is_long = false;
    h->_rows = 1;
    h->_prev_pid = sh_current_top_pid();
    h->_room_cb = room_cb;
    h->_done_cb = done_cb;
    h->_release_cb = release_cb;
    h->_ctx = ctx;
    atomic_store(&h->_done, false);
    NSString *hintStr = hint ? [NSString stringWithUTF8String:hint] : @"";

    sh_on_main(^{
        @autoreleasepool {
            if (atomic_load(&h->_done)) return;
            sh_ui_ensure_app();
            NSFont *font = [NSFont fontWithName:@"PingFangSC-Regular" size:font_size] ?: [NSFont systemFontOfSize:font_size];
            int32_t row_h = (int32_t)ceil(font.ascender - font.descender + font.leading + 2.0);
            if (row_h > 0) h->_row_h = row_h;

            NSRect frame = sh_cg_to_cocoa_rect((CGFloat)cg_x, (CGFloat)cg_y, (CGFloat)h->_short_w, (CGFloat)h->_row_h);
            ShTypePanel *panel = [[ShTypePanel alloc]
                initWithContentRect:frame
                          styleMask:NSWindowStyleMaskBorderless
                            backing:NSBackingStoreBuffered
                              defer:NO];
            panel.opaque = YES;
            panel.backgroundColor = [NSColor whiteColor];
            panel.hasShadow = NO;
            panel.hidesOnDeactivate = NO;
            panel.level = NSStatusWindowLevel + 2;
            panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
            panel.sharingType = NSWindowSharingNone;
            panel.delegate = h;

            NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, h->_short_w, h->_row_h)];
            scroll.hasVerticalScroller = NO;
            scroll.hasHorizontalScroller = NO;
            scroll.drawsBackground = YES;
            scroll.backgroundColor = [NSColor whiteColor];
            scroll.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;

            ShTypeTextView *tv = [[ShTypeTextView alloc] initWithFrame:NSMakeRect(0, 0, h->_short_w, h->_row_h)];
            tv.font = font;
            tv.textColor = [NSColor colorWithSRGBRed:0x22/255.0 green:0x25/255.0 blue:0x2D/255.0 alpha:1.0];
            tv.backgroundColor = [NSColor whiteColor];
            tv.drawsBackground = YES;
            tv.richText = NO;
            tv.allowsUndo = YES;
            tv.textContainerInset = NSMakeSize(0, 0);
            tv.textContainer.lineFragmentPadding = 0.0;
            tv.minSize = NSMakeSize(0, h->_row_h);
            tv.maxSize = NSMakeSize(FLT_MAX, FLT_MAX);
            tv.verticallyResizable = YES;
            tv.horizontallyResizable = NO;
            tv.autoresizingMask = NSViewWidthSizable;
            tv.delegate = h;
            tv->_hint = hintStr;

            __weak ShTypeBoxHandle *weakH = h;
            tv->_onSubmit = ^(NSString *s) {
                [weakH finishWith:s];
            };
            tv->_onCancel = ^{
                [weakH finishWith:nil];
            };

            scroll.documentView = tv;
            panel.contentView = scroll;
            h->_panel = panel;
            h->_scroll = scroll;
            h->_tv = tv;

            uint32_t wid = (uint32_t)panel.windowNumber;
            if (wid != 0) {
                sh_register_excluded_window(wid, true);
            }
            [[NSApplication sharedApplication] activateIgnoringOtherApps:YES];
            [panel makeKeyAndOrderFront:nil];
            [panel makeFirstResponder:tv];
        }
    });
    return (void *)CFBridgingRetain(h);
}

void sh_typebox_set_frame(void *ptr, int32_t x0, int32_t y0, int32_t x1, int32_t y1) {
    if (!ptr) return;
    ShTypeBoxHandle *h = (__bridge ShTypeBoxHandle *)ptr;
    sh_on_main(^{
        if (atomic_load(&h->_done) || !h->_panel) return;
        CGFloat w = MAX((CGFloat)(x1 - x0), 1.0);
        CGFloat ht = MAX((CGFloat)(y1 - y0), 1.0);
        NSRect f = sh_cg_to_cocoa_rect((CGFloat)x0, (CGFloat)y0, w, ht);
        [h->_panel setFrame:f display:YES];
    });
}

void sh_typebox_close(void *ptr) {
    if (!ptr) return;
    ShTypeBoxHandle *h = (__bridge ShTypeBoxHandle *)ptr;
    sh_on_main(^{
        ShReleaseCtxCb rel = h->_release_cb;
        void *ctx = h->_ctx;
        h->_room_cb = NULL;
        h->_done_cb = NULL;
        h->_release_cb = NULL;
        h->_ctx = NULL;
        [h finishWith:nil];
        if (rel && ctx) {
            rel(ctx);
        }
        (void)CFBridgingRelease(ptr);
    });
}

// ---------------------------------------------------------------------------
// Menu Bar NSStatusItem & Ball Right-Click Menu
// ---------------------------------------------------------------------------

typedef struct {
    int32_t item_id;
    char title[128];
    bool enabled;
    bool separator_before;
} ShMenuItem;

typedef size_t (*ShMenuQueryCb)(void *ctx, bool is_ball, ShMenuItem *out, size_t cap);
typedef void (*ShMenuActionCb)(void *ctx, int32_t action_id);

@interface ShTrayHandle : NSObject <NSMenuDelegate> {
@public
    NSStatusItem *_statusItem;
    NSImage *_iconOn;
    NSImage *_iconOff;
    ShMenuQueryCb _query_cb;
    ShMenuActionCb _action_cb;
    ShReleaseCtxCb _release_cb;
    void *_ctx;
    bool _is_ball_menu;
}
- (NSMenu *)buildMenu:(bool)isBall;
- (void)onMenuPick:(NSMenuItem *)sender;
@end

@implementation ShTrayHandle
- (NSMenu *)buildMenu:(bool)isBall {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"SayHand"];
    menu.autoenablesItems = NO;
    ShMenuItem items[16];
    size_t n = _query_cb ? _query_cb(_ctx, isBall, items, 16) : 0;
    for (size_t i = 0; i < n; i++) {
        if (items[i].separator_before) {
            [menu addItem:[NSMenuItem separatorItem]];
        }
        NSString *title = [NSString stringWithUTF8String:items[i].title] ?: @"";
        NSMenuItem *mi = [[NSMenuItem alloc] initWithTitle:title action:@selector(onMenuPick:) keyEquivalent:@""];
        mi.target = self;
        mi.tag = items[i].item_id;
        mi.enabled = items[i].enabled;
        [menu addItem:mi];
    }
    return menu;
}

- (void)menuNeedsUpdate:(NSMenu *)menu {
    [menu removeAllItems];
    NSMenu *fresh = [self buildMenu:false];
    for (NSMenuItem *it in [fresh.itemArray copy]) {
        [fresh removeItem:it];
        [menu addItem:it];
    }
}

- (void)onMenuPick:(NSMenuItem *)sender {
    if (_action_cb) {
        _action_cb(_ctx, (int32_t)sender.tag);
    }
}
@end

static NSImage *sh_png_image(const uint8_t *bytes, size_t len, CGFloat side) {
    if (!bytes || len == 0) return nil;
    NSData *d = [NSData dataWithBytes:bytes length:len];
    NSImage *img = [[NSImage alloc] initWithData:d];
    if (img) {
        img.size = NSMakeSize(side, side);
        img.template = NO;
    }
    return img;
}

void *sh_tray_create(
    const uint8_t *icon_png,
    size_t icon_len,
    const uint8_t *off_png,
    size_t off_len,
    ShMenuQueryCb query_cb,
    ShMenuActionCb action_cb,
    ShReleaseCtxCb release_cb,
    void *ctx
) {
    ShTrayHandle *h = [[ShTrayHandle alloc] init];
    h->_query_cb = query_cb;
    h->_action_cb = action_cb;
    h->_release_cb = release_cb;
    h->_ctx = ctx;
    h->_iconOn = sh_png_image(icon_png, icon_len, 18.0);
    h->_iconOff = sh_png_image(off_png, off_len, 18.0);

    dispatch_block_t setup = ^{
        sh_ui_ensure_app();
        NSStatusItem *item = [[NSStatusBar systemStatusBar] statusItemWithLength:NSVariableStatusItemLength];
        if (item.button) {
            item.button.image = h->_iconOn;
            item.button.toolTip = @"SayHand";
        }
        NSMenu *menu = [[NSMenu alloc] initWithTitle:@"SayHand"];
        menu.autoenablesItems = NO;
        menu.delegate = h;
        item.menu = menu;
        h->_statusItem = item;
    };
    if ([NSThread isMainThread]) {
        setup();
    } else {
        dispatch_async(dispatch_get_main_queue(), setup);
    }
    return (void *)CFBridgingRetain(h);
}

void sh_tray_set_pale(void *ptr, bool pale) {
    if (!ptr) return;
    ShTrayHandle *h = (__bridge ShTrayHandle *)ptr;
    sh_on_main(^{
        if (h->_statusItem && h->_statusItem.button) {
            h->_statusItem.button.image = pale ? h->_iconOff : h->_iconOn;
        }
    });
}

void sh_tray_popup_ball_menu(void *ptr) {
    if (!ptr) return;
    ShTrayHandle *h = (__bridge ShTrayHandle *)ptr;
    sh_on_main(^{
        NSMenu *m = [h buildMenu:true];
        NSPoint loc = [NSEvent mouseLocation];
        [m popUpMenuPositioningItem:nil atLocation:NSMakePoint(loc.x, loc.y - 6.0) inView:nil];
    });
}

void sh_tray_destroy(void *ptr) {
    if (!ptr) return;
    ShTrayHandle *h = (__bridge ShTrayHandle *)ptr;
    sh_on_main(^{
        ShReleaseCtxCb rel = h->_release_cb;
        void *ctx = h->_ctx;
        h->_query_cb = NULL;
        h->_action_cb = NULL;
        h->_release_cb = NULL;
        h->_ctx = NULL;
        if (h->_statusItem) {
            [[NSStatusBar systemStatusBar] removeStatusItem:h->_statusItem];
            h->_statusItem = nil;
        }
        if (rel && ctx) {
            rel(ctx);
        }
        (void)CFBridgingRelease(ptr);
    });
}

// ---------------------------------------------------------------------------
// WKWebView Settings Window (compatible with assets/settings.html verbatim)
// ---------------------------------------------------------------------------

typedef void (*ShWebMsgCb)(void *ctx, const char *json_utf8);
typedef void (*ShWebClosedCb)(void *ctx);

@interface ShSettingsHandle : NSObject <WKScriptMessageHandler, WKNavigationDelegate, NSWindowDelegate> {
@public
    NSWindow *_window;
    WKWebView *_web;
    ShWebMsgCb _msg_cb;
    ShWebClosedCb _closed_cb;
    void *_ctx;
    void *_retained_self;
    bool _initial_loaded;
    atomic_bool _closed;
}
- (void)teardownOnMain;
@end

@implementation ShSettingsHandle
- (void)userContentController:(WKUserContentController *)userContentController didReceiveScriptMessage:(WKScriptMessage *)message {
    (void)userContentController;
    if (atomic_load(&_closed) || !_msg_cb) {
        return;
    }
    NSString *jsonStr = nil;
    if ([message.body isKindOfClass:[NSString class]]) {
        jsonStr = (NSString *)message.body;
    } else if ([NSJSONSerialization isValidJSONObject:message.body]) {
        NSData *d = [NSJSONSerialization dataWithJSONObject:message.body options:0 error:nil];
        if (d) {
            jsonStr = [[NSString alloc] initWithData:d encoding:NSUTF8StringEncoding];
        }
    }
    if (jsonStr) {
        _msg_cb(_ctx, [jsonStr UTF8String]);
    }
}

- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)navigationAction decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    (void)webView;
    NSURL *url = navigationAction.request.URL;
    if (!_initial_loaded || !url || [url.absoluteString isEqualToString:@"about:blank"] || [url.scheme isEqualToString:@"data"]) {
        _initial_loaded = true;
        decisionHandler(WKNavigationActionPolicyAllow);
    } else {
        decisionHandler(WKNavigationActionPolicyCancel);
    }
}

- (void)teardownOnMain {
    if (atomic_exchange(&_closed, true)) {
        return;
    }
    if (_web) {
        [_web.configuration.userContentController removeScriptMessageHandlerForName:@"sayhand"];
        _web.navigationDelegate = nil;
        _web = nil;
    }
    if (_window) {
        _window.delegate = nil;
        _window = nil;
    }
    ShWebClosedCb cb = _closed_cb;
    void *ctx = _ctx;
    _msg_cb = NULL;
    _closed_cb = NULL;
    _ctx = NULL;
    if (cb) {
        cb(ctx);
    }
    if (_retained_self) {
        void *selfPtr = _retained_self;
        _retained_self = NULL;
        (void)CFBridgingRelease(selfPtr);
    }
}

- (void)windowWillClose:(NSNotification *)notification {
    (void)notification;
    [self teardownOnMain];
}
@end

void *sh_settings_open(
    const char *html_utf8,
    float width,
    float height,
    ShWebMsgCb msg_cb,
    ShWebClosedCb closed_cb,
    void *ctx
) {
    NSString *html = html_utf8 ? [NSString stringWithUTF8String:html_utf8] : @"";
    ShSettingsHandle *h = [[ShSettingsHandle alloc] init];
    h->_msg_cb = msg_cb;
    h->_closed_cb = closed_cb;
    h->_ctx = ctx;
    h->_initial_loaded = false;
    atomic_store(&h->_closed, false);
    void *retained = (void *)CFBridgingRetain(h);
    h->_retained_self = retained;

    sh_on_main(^{
        @autoreleasepool {
            if (atomic_load(&h->_closed)) return;
            sh_ui_ensure_app();

            WKWebViewConfiguration *cfg = [[WKWebViewConfiguration alloc] init];
            cfg.websiteDataStore = [WKWebsiteDataStore nonPersistentDataStore];
            WKUserContentController *ucc = [[WKUserContentController alloc] init];
            NSString *shim = @
                "(function(){"
                "  var _ls = [];"
                "  window.chrome = window.chrome || {};"
                "  window.chrome.webview = {"
                "    postMessage: function(m){"
                "      try { window.webkit.messageHandlers.sayhand.postMessage(JSON.stringify(m)); } catch(e) {}"
                "    },"
                "    addEventListener: function(t, fn){ if(t==='message' && typeof fn==='function') _ls.push(fn); },"
                "    _dispatch: function(data){ for(var i=0;i<_ls.length;i++){ try{_ls[i]({data:data});}catch(e){} } }"
                "  };"
                "})();";
            WKUserScript *script = [[WKUserScript alloc] initWithSource:shim
                                                          injectionTime:WKUserScriptInjectionTimeAtDocumentStart
                                                       forMainFrameOnly:YES];
            [ucc addUserScript:script];
            [ucc addScriptMessageHandler:h name:@"sayhand"];
            cfg.userContentController = ucc;

            NSScreen *screen = [NSScreen mainScreen];
            NSRect vis = screen ? screen.visibleFrame : NSMakeRect(0, 0, 1440, 900);
            CGFloat cw = MIN((CGFloat)width, vis.size.width - 40.0);
            CGFloat ch = MIN((CGFloat)height, vis.size.height - 60.0);
            NSRect frame = NSMakeRect(
                vis.origin.x + (vis.size.width - cw) * 0.5,
                vis.origin.y + (vis.size.height - ch) * 0.5,
                cw,
                ch
            );
            NSWindowStyleMask mask = NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskMiniaturizable;
            NSWindow *win = [[NSWindow alloc] initWithContentRect:frame styleMask:mask backing:NSBackingStoreBuffered defer:NO];
            win.title = @"SayHand";
            win.titlebarAppearsTransparent = YES;
            win.backgroundColor = [NSColor colorWithSRGBRed:0xFC/255.0 green:0xFC/255.0 blue:0xFD/255.0 alpha:1.0];
            win.releasedWhenClosed = NO;
            win.delegate = h;

            WKWebView *web = [[WKWebView alloc] initWithFrame:NSMakeRect(0, 0, cw, ch) configuration:cfg];
            web.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
            web.navigationDelegate = h;
            [web setValue:@NO forKey:@"drawsBackground"];
            win.contentView = web;

            h->_window = win;
            h->_web = web;
            [web loadHTMLString:html baseURL:nil];
            [[NSApplication sharedApplication] activateIgnoringOtherApps:YES];
            [win makeKeyAndOrderFront:nil];
        }
    });
    return retained;
}

void sh_settings_post_json(void *ptr, const char *json_utf8) {
    if (!ptr || !json_utf8) return;
    ShSettingsHandle *h = (__bridge ShSettingsHandle *)ptr;
    NSString *jsonStr = [NSString stringWithUTF8String:json_utf8];
    if (!jsonStr) return;
    sh_on_main(^{
        if (atomic_load(&h->_closed) || !h->_web) return;
        NSString *js = [NSString stringWithFormat:@"window.chrome&&window.chrome.webview&&window.chrome.webview._dispatch(%@);", jsonStr];
        [h->_web evaluateJavaScript:js completionHandler:nil];
    });
}

void sh_settings_focus(void *ptr) {
    if (!ptr) return;
    ShSettingsHandle *h = (__bridge ShSettingsHandle *)ptr;
    sh_on_main(^{
        if (atomic_load(&h->_closed) || !h->_window) return;
        [[NSApplication sharedApplication] activateIgnoringOtherApps:YES];
        [h->_window deminiaturize:nil];
        [h->_window makeKeyAndOrderFront:nil];
    });
}

void sh_settings_fit(void *ptr, float width, float height) {
    if (!ptr) return;
    ShSettingsHandle *h = (__bridge ShSettingsHandle *)ptr;
    sh_on_main(^{
        if (atomic_load(&h->_closed) || !h->_window) return;
        NSScreen *screen = h->_window.screen ?: [NSScreen mainScreen];
        NSRect vis = screen ? screen.visibleFrame : NSMakeRect(0, 0, 1440, 900);
        CGFloat cw = MIN((CGFloat)width, vis.size.width - 40.0);
        CGFloat ch = MIN((CGFloat)height, vis.size.height - 60.0);
        [h->_window setContentSize:NSMakeSize(cw, ch)];
        NSRect wf = h->_window.frame;
        [h->_window setFrameOrigin:NSMakePoint(
            vis.origin.x + (vis.size.width - wf.size.width) * 0.5,
            vis.origin.y + (vis.size.height - wf.size.height) * 0.5
        )];
    });
}

bool sh_settings_ball_origin(void *ptr, float rel_x, float rel_y, float rel_side, float *out_x, float *out_y, float *out_side) {
    if (!ptr) return false;
    ShSettingsHandle *h = (__bridge ShSettingsHandle *)ptr;
    if (atomic_load(&h->_closed) || !h->_window || ![NSThread isMainThread]) {
        return false;
    }
    NSRect contentRect = [h->_window contentRectForFrameRect:h->_window.frame];
    CGFloat k = contentRect.size.width / 440.0;
    CGFloat cg_top = sh_primary_height() - (contentRect.origin.y + contentRect.size.height);
    if (out_x) *out_x = (float)(contentRect.origin.x + rel_x * k);
    if (out_y) *out_y = (float)(cg_top + rel_y * k);
    if (out_side) *out_side = (float)(rel_side * k);
    return true;
}

void sh_settings_close(void *ptr) {
    if (!ptr) return;
    ShSettingsHandle *h = (__bridge ShSettingsHandle *)ptr;
    sh_on_main(^{
        if (atomic_load(&h->_closed)) {
            return;
        }
        if (h->_window) {
            [h->_window orderOut:nil];
            [h->_window close];
        } else {
            [h teardownOnMain];
        }
    });
}
