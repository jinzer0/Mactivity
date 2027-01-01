#import <AppKit/AppKit.h>
#include <stdint.h>
#include <string.h>

size_t mactivity_app_icon_png(const char *path, size_t length, uint8_t *output, size_t capacity) {
    @autoreleasepool {
        NSFileManager *files = NSFileManager.defaultManager;
        NSString *bundle = [files stringWithFileSystemRepresentation:path length:length];
        BOOL directory = NO;
        if (!bundle || ![files fileExistsAtPath:bundle isDirectory:&directory] || !directory) {
            return 0;
        }

        // iconForFile is thread-safe. Draw a private image into a thread-local bitmap context.
        NSImage *image = [[NSWorkspace.sharedWorkspace iconForFile:bundle] copy];
        if (!image.isValid) return 0;
        const NSInteger side = 64;
        NSBitmapImageRep *bitmap = [[NSBitmapImageRep alloc]
            initWithBitmapDataPlanes:NULL pixelsWide:side pixelsHigh:side bitsPerSample:8
            samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace
            bytesPerRow:0 bitsPerPixel:0];
        NSGraphicsContext *context = [NSGraphicsContext graphicsContextWithBitmapImageRep:bitmap];
        if (!context || !bitmap.bitmapData) return 0;
        memset(bitmap.bitmapData, 0, bitmap.bytesPerPlane);

        [NSGraphicsContext saveGraphicsState];
        NSGraphicsContext.currentContext = context;
        context.imageInterpolation = NSImageInterpolationHigh;
        [image drawInRect:NSMakeRect(0, 0, side, side) fromRect:NSZeroRect
                operation:NSCompositingOperationSourceOver fraction:1];
        [NSGraphicsContext restoreGraphicsState];

        NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        if (!png.length || png.length > capacity) return 0;
        [png getBytes:output length:png.length];
        return png.length;
    }
}
