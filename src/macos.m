#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

bool player_round(NSView *view, double scale) {
    if (!view.window) return false;
    view.wantsLayer = YES;
    if (!view.layer) return false;
    view.window.opaque = NO;
    view.window.backgroundColor = NSColor.clearColor;
    // Slint logical pixels and AppKit points can differ with a scale override.
    view.layer.cornerRadius = 8 * scale / view.window.backingScaleFactor;
    view.layer.masksToBounds = YES;
    [view.window invalidateShadow];
    return true;
}

bool player_pin(NSView *view, bool enabled) {
    NSWindowLevel level = enabled ? NSFloatingWindowLevel : NSNormalWindowLevel;
    NSWindow *window = view.window;
    window.level = level;
    return window && window.level == level;
}

size_t player_text(const unsigned char *bytes, size_t len, bool bold, double scale,
                   size_t width, size_t height, unsigned char *pixels) {
    @autoreleasepool {
        NSString *text = [[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
        NSFont *font = [NSFont systemFontOfSize:12 * scale
                                        weight:bold ? NSFontWeightBold : NSFontWeightRegular];
        NSMutableParagraphStyle *style = [[NSMutableParagraphStyle alloc] init];
        style.lineBreakMode = NSLineBreakByTruncatingTail;
        NSDictionary *attrs = @{NSFontAttributeName: font, NSForegroundColorAttributeName: NSColor.whiteColor,
                                NSParagraphStyleAttributeName: style};
        NSSize size = [text sizeWithAttributes:attrs];
        if (!pixels) return ceil(size.width);

        CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
        CGContextRef ctx = CGBitmapContextCreate(pixels, width, height, 8, width * 4, rgb,
                                                 kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(rgb);
        if (!ctx) return 0;
        [NSGraphicsContext saveGraphicsState];
        NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:ctx flipped:NO];
        [text drawInRect:NSMakeRect(0, floor((height - size.height) / 2), width, ceil(size.height))
          withAttributes:attrs];
        [NSGraphicsContext restoreGraphicsState];
        CGContextRelease(ctx);
        return width;
    }
}
