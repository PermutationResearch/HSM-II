#pragma once
#import <AppKit/AppKit.h>

// The caller supplies a 16 pt box in flipped coordinates. Draw on a 24-unit
// grid so strokes, joins, and the negative space scale together on Retina.
static void hsmPaneGlyph(NSString *label, NSRect box, NSColor *ink) {
    if (!label.length || NSIsEmptyRect(box) || !ink) return;
    [NSGraphicsContext saveGraphicsState];
    NSAffineTransform *t = [NSAffineTransform transform];
    [t translateXBy:NSMinX(box) yBy:NSMinY(box)];
    [t scaleXBy:NSWidth(box) / 24.0 yBy:NSHeight(box) / 24.0];
    [t concat];
    [ink set];
    NSBezierPath *p = [NSBezierPath bezierPath];
    p.lineCapStyle = NSLineCapStyleRound;
    p.lineJoinStyle = NSLineJoinStyleRound;
    p.lineWidth = 2.1;
    NSString *name = label.lowercaseString;

#define HSM_MOVE(x,y) [p moveToPoint:NSMakePoint((x),(y))]
#define HSM_LINE(x,y) [p lineToPoint:NSMakePoint((x),(y))]
#define HSM_CURVE(x1,y1,x2,y2,x,y) [p curveToPoint:NSMakePoint((x),(y)) controlPoint1:NSMakePoint((x1),(y1)) controlPoint2:NSMakePoint((x2),(y2))]
#define HSM_ROUND(x,y,w,h,r) [p appendBezierPathWithRoundedRect:NSMakeRect((x),(y),(w),(h)) xRadius:(r) yRadius:(r)]
    if ([name hasPrefix:@"paste"] || [name hasPrefix:@"open scrollback"]) {
        HSM_MOVE(14,2); HSM_LINE(6,2);
        HSM_CURVE(4.9,2,4,2.9,4,4); HSM_LINE(4,20);
        HSM_CURVE(4,21.1,4.9,22,6,22); HSM_LINE(18,22);
        HSM_CURVE(19.1,22,20,21.1,20,20); HSM_LINE(20,8);
        HSM_LINE(14,2); HSM_LINE(14,7);
        HSM_CURVE(14,7.55,14.45,8,15,8); HSM_LINE(20,8);
        if ([name hasPrefix:@"paste"]) {
            HSM_MOVE(8,9); HSM_LINE(10,9);
            HSM_MOVE(8,13); HSM_LINE(16,13);
            HSM_MOVE(8,17); HSM_LINE(16,17);
        }
    } else if ([name hasPrefix:@"copy link"]) {
        HSM_MOVE(11,5.8); HSM_LINE(12.6,4.2);
        HSM_CURVE(17.1,-.3,24.2,6.7,19.8,11.3); HSM_LINE(18.2,13);
        HSM_MOVE(13,18.2); HSM_LINE(11.4,19.8);
        HSM_CURVE(6.9,24.3,-.2,17.3,4.2,12.7); HSM_LINE(5.8,11);
        HSM_MOVE(8.8,15.2); HSM_LINE(15.2,8.8);
    } else if ([name hasPrefix:@"copy"]) {
        HSM_ROUND(8,8,14,14,2);
        HSM_MOVE(4,16); HSM_CURVE(2.9,16,2,15.1,2,14);
        HSM_LINE(2,4); HSM_CURVE(2,2.9,2.9,2,4,2);
        HSM_LINE(14,2); HSM_CURVE(15.1,2,16,2.9,16,4);
    } else if ([name hasPrefix:@"select all"]) {
        HSM_ROUND(9,9,6,6,1);
        HSM_MOVE(3,6); HSM_LINE(3,5); HSM_CURVE(3,3.9,3.9,3,5,3); HSM_LINE(7,3);
        HSM_MOVE(10.5,3); HSM_LINE(13.5,3);
        HSM_MOVE(17,3); HSM_LINE(19,3); HSM_CURVE(20.1,3,21,3.9,21,5); HSM_LINE(21,7);
        HSM_MOVE(21,10.5); HSM_LINE(21,13.5);
        HSM_MOVE(21,17); HSM_LINE(21,19); HSM_CURVE(21,20.1,20.1,21,19,21); HSM_LINE(17,21);
        HSM_MOVE(13.5,21); HSM_LINE(10.5,21);
        HSM_MOVE(7,21); HSM_LINE(5,21); HSM_CURVE(3.9,21,3,20.1,3,19); HSM_LINE(3,17);
        HSM_MOVE(3,13.5); HSM_LINE(3,10.5);
    } else if ([name hasPrefix:@"split"]) {
        p.lineWidth = 1.9;
        HSM_ROUND(3.5,3.5,17,17,1.6);
        if ([name containsString:@"down"] || [name containsString:@"below"]) {
            HSM_MOVE(3.5,12); HSM_LINE(20.5,12);
        } else if ([name containsString:@"right"]) {
            HSM_MOVE(12,3.5); HSM_LINE(12,20.5);
        } else {
            HSM_MOVE(9.2,3.5); HSM_LINE(9.2,20.5);
            HSM_MOVE(14.8,3.5); HSM_LINE(14.8,20.5);
        }
    } else if ([name containsString:@"picture"]) {
        HSM_ROUND(2.5,4,19,16,2.6);
        HSM_ROUND(12.2,12.4,6,4.5,1.2);
    } else if ([name containsString:@"zoom"]) {
        HSM_MOVE(15,3); HSM_LINE(21,3); HSM_LINE(21,9);
        HSM_MOVE(21,3); HSM_LINE(14,10);
        HSM_MOVE(9,21); HSM_LINE(3,21); HSM_LINE(3,15);
        HSM_MOVE(3,21); HSM_LINE(10,14);
    } else if ([name hasPrefix:@"move"]) {
        HSM_MOVE(5,12); HSM_LINE(19,12);
        HSM_MOVE(12,5); HSM_LINE(19,12); HSM_LINE(12,19);
    } else if ([name hasPrefix:@"park"]) {
        HSM_MOVE(15.8,5); HSM_LINE(19,6);
        HSM_CURVE(20.5,6.4,20.8,7.3,20.4,8.7); HSM_LINE(17.4,19);
        HSM_MOVE(4.7,6.3); HSM_LINE(12.1,5.2);
        HSM_CURVE(13.4,5,14.2,5.8,14.4,7.1); HSM_LINE(16,17.9);
        HSM_CURVE(16.2,19.1,15.3,19.9,14.1,20.1); HSM_LINE(7.2,21);
        HSM_CURVE(5.8,21.2,5.1,20.4,4.9,19.1); HSM_LINE(3.4,8.9);
        HSM_CURVE(3.1,7.4,3.6,6.5,4.7,6.3);
    } else if ([name hasPrefix:@"find"]) {
        [p appendBezierPathWithOvalInRect:NSMakeRect(3,3,16,16)];
        HSM_MOVE(16.9,16.9); HSM_LINE(21,21);
    } else if ([name hasPrefix:@"clear"]) {
        HSM_MOVE(3,6); HSM_LINE(21,6);
        HSM_MOVE(8,6); HSM_LINE(8,4); HSM_CURVE(8,2.9,8.9,2,10,2);
        HSM_LINE(14,2); HSM_CURVE(15.1,2,16,2.9,16,4); HSM_LINE(16,6);
        HSM_MOVE(5,6); HSM_LINE(5,20); HSM_CURVE(5,21.1,5.9,22,7,22);
        HSM_LINE(17,22); HSM_CURVE(18.1,22,19,21.1,19,20); HSM_LINE(19,6);
        HSM_MOVE(10,11); HSM_LINE(10,17); HSM_MOVE(14,11); HSM_LINE(14,17);
    } else if ([name containsString:@"record"]) {
        [p appendBezierPathWithOvalInRect:NSMakeRect(2,2,20,20)];
        if ([name hasPrefix:@"stop"]) {
            [NSBezierPath fillRect:NSMakeRect(9,9,6,6)];
        } else {
            [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(10,10,4,4)] fill];
        }
    } else if ([name hasPrefix:@"restart"]) {
        for (int i=0; i<2; i++) {
            CGFloat x = 2 + i * 10;
            HSM_MOVE(x+.5,11); HSM_LINE(x+7.4,4.4);
            HSM_CURVE(x+8.5,3.4,x+10,4,x+10,5.6); HSM_LINE(x+10,18.4);
            HSM_CURVE(x+10,20,x+8.5,20.6,x+7.4,19.6); HSM_LINE(x+.5,13);
            HSM_CURVE(x-.1,12.4,x-.1,11.6,x+.5,11);
        }
    } else if ([name hasPrefix:@"close"]) {
        HSM_MOVE(6,6); HSM_LINE(18,18); HSM_MOVE(18,6); HSM_LINE(6,18);
    } else if ([name isEqualToString:@"chevron"]) {
        p.lineWidth = 1.65;
        HSM_MOVE(10,7.5); HSM_LINE(14.5,12); HSM_LINE(10,16.5);
    }
#undef HSM_MOVE
#undef HSM_LINE
#undef HSM_CURVE
#undef HSM_ROUND
    [p stroke];
    [NSGraphicsContext restoreGraphicsState];
}
