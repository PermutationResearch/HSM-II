// Render boards offscreen so a model can inspect a region even in headless Chat.
#import <AppKit/AppKit.h>
#include <cmath>
#include <cstdio>

static NSColor *color(NSString *value, NSColor *fallback) {
    if (![value isKindOfClass:NSString.class] || !value.length) return fallback;
    if ([value isEqual:@"none"] || [value isEqual:@"transparent"]) return NSColor.clearColor;
    if (![value hasPrefix:@"#"]) return NSColor.blackColor;
    unsigned n = 0;
    [[NSScanner scannerWithString:[value substringFromIndex:1]] scanHexInt:&n];
    return [NSColor colorWithSRGBRed:((n>>16)&255)/255.0 green:((n>>8)&255)/255.0 blue:(n&255)/255.0 alpha:1];
}

static void draw(NSDictionary *s, CGContextRef c) {
    NSArray *b = s[@"box"];
    NSRect r = NSMakeRect([b[0] doubleValue],[b[1] doubleValue],[b[2] doubleValue],[b[3] doubleValue]);
    CGFloat x=[s[@"x"] doubleValue],y=[s[@"y"] doubleValue];
    CGFloat w=[s[@"w"] doubleValue],h=[s[@"h"] doubleValue];
    CGContextSaveGState(c);
    CGContextTranslateCTM(c, NSMidX(r), NSMidY(r));
    CGContextRotateCTM(c,[s[@"rotation"] doubleValue] * M_PI/180.0);
    CGContextTranslateCTM(c,-NSMidX(r),-NSMidY(r));
    CGContextSetAlpha(c,[(s[@"opacity"] ?: @1) doubleValue]);
    NSColor *ink = color(s[@"color"],NSColor.blackColor);
    NSString *kind = s[@"kind"];
    if ([kind isEqual:@"text"]) {
        NSFont *font = [NSFont systemFontOfSize:[(s[@"fontSize"] ?: @16) doubleValue]];
        [s[@"text"] drawAtPoint:NSMakePoint(x,y-font.ascender) withAttributes:@{NSFontAttributeName:font,NSForegroundColorAttributeName:ink}];
    } else if ([kind isEqual:@"image"]) {
        NSString *content = [[s[@"src"] componentsSeparatedByString:@","] lastObject];
        NSData *bytes = [[NSData alloc] initWithBase64EncodedString:content options:0];
        NSImage *image = [[NSImage alloc] initWithData:bytes];
        [image drawInRect:r fromRect:NSZeroRect operation:NSCompositingOperationSourceOver fraction:1 respectFlipped:YES hints:nil];
    } else {
        NSBezierPath *path = [NSBezierPath bezierPath];
        if ([kind isEqual:@"rect"]) [path appendBezierPathWithRect:r];
        if ([kind isEqual:@"ellipse"]) [path appendBezierPathWithOvalInRect:r];
        if ([kind isEqual:@"arrow"]) {
            double a=atan2(h,w);
            [path moveToPoint:NSMakePoint(x,y)];
            [path lineToPoint:NSMakePoint(x+w,y+h)];
            for (double d = -.5; d <= .5; d+=1) {
                [path moveToPoint:NSMakePoint(x+w,y+h)];
                [path lineToPoint:NSMakePoint(x+w-12*cos(a+d),y+h-12*sin(a+d))];
            }
        }
        if ([kind isEqual:@"ink"]) {
            for (NSString *p in s[@"points"]) {
                NSArray *pair = [p componentsSeparatedByString:@","];
                NSPoint pt=NSMakePoint([pair[0] doubleValue],[pair[1] doubleValue]);
                if (path.isEmpty) [path moveToPoint:pt]; else [path lineToPoint:pt];
            }
        }
        path.lineWidth=[(s[@"strokeWidth"] ?: @2) doubleValue];
        path.lineCapStyle=NSLineCapStyleRound;
        [color(s[@"fill"],NSColor.clearColor) setFill];
        [path fill];
        [ink setStroke];
        if (path.lineWidth>0) [path stroke];
    }
    CGContextRestoreGState(c);
}

int main() {
    @autoreleasepool {
        NSData *raw = [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFile];
        NSDictionary *board = [NSJSONSerialization JSONObjectWithData:raw options:0 error:nil];
        NSDictionary *a=board[@"area"];
        double w=[a[@"w"] doubleValue],h=[a[@"h"] doubleValue];
        if (!(w>0 && h>0)) return 1;
        double scale = fmin(2., 2048./fmax(w,h));
        NSInteger width = ceil(w*scale),height = ceil(h*scale);
        NSBitmapImageRep *bitmap = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nil pixelsWide:width pixelsHigh:height bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:0 bitsPerPixel:0];
        NSGraphicsContext *ctx = [NSGraphicsContext graphicsContextWithBitmapImageRep:bitmap];
        if (!ctx) return 2;
        CGContextRef c = ctx.CGContext;
        NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:c flipped:YES];
        CGContextSetRGBFillColor(c,1,1,1,1);
        CGContextFillRect(c,CGRectMake(0,0,width,height));
        CGContextTranslateCTM(c,0,height);
        CGContextScaleCTM(c,scale,-scale);
        CGContextTranslateCTM(c,-[a[@"x"] doubleValue],-[a[@"y"] doubleValue]);
        for (NSDictionary *s in board[@"items"]) draw(s,c);
        NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        if (!png) return 3;
        fputs([png base64EncodedStringWithOptions:0].UTF8String,stdout);
    }
    return 0;
}
