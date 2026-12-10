#import <AppKit/AppKit.h>

typedef void (*DocumentChoice)(void *, int32_t, const char *);

void typologue_macos_pick_file(void *owner, const char *title, const char *accept,
                               const char *extensions, const char *filename,
                               void *context, DocumentChoice callback) {
    NSWindow *parent = (__bridge NSWindow *)owner;
    if (!NSThread.isMainThread || parent == nil || parent.attachedSheet != nil) {
        callback(context, -1, NULL);
        return;
    }
    NSString *types = [NSString stringWithUTF8String:extensions];
    if (types.length == 0) {
        callback(context, -1, NULL);
        return;
    }

    NSSavePanel *panel;
    if (filename == NULL) {
        NSOpenPanel *open = [NSOpenPanel openPanel];
        open.canChooseFiles = YES;
        open.canChooseDirectories = NO;
        open.allowsMultipleSelection = NO;
        panel = open;
    } else {
        panel = [NSSavePanel savePanel];
        panel.nameFieldStringValue = [NSString stringWithUTF8String:filename];
        panel.canCreateDirectories = YES;
    }
    // Extension filtering also works on macOS versions before UniformTypeIdentifiers.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    panel.allowedFileTypes = [types componentsSeparatedByString:@";"];
#pragma clang diagnostic pop
    panel.allowsOtherFileTypes = NO;
    if (title[0] != '\0') panel.title = [NSString stringWithUTF8String:title];
    if (accept[0] != '\0') panel.prompt = [NSString stringWithUTF8String:accept];

    [panel beginSheetModalForWindow:parent completionHandler:^(NSModalResponse response) {
        if (response != NSModalResponseOK) {
            callback(context, 0, NULL);
            return;
        }
        NSURL *url = panel.URL;
        const char *path = url.isFileURL ? url.fileSystemRepresentation : NULL;
        callback(context, path != NULL ? 1 : -1, path);
    }];
}

static NSURL *archiveURL(const char *path) {
    return [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
}

int32_t typologue_macos_can_trash_file(const char *path) {
    @autoreleasepool {
        NSURL *url = archiveURL(path);
        NSFileManager *files = [NSFileManager defaultManager];
        NSNumber *readOnlyVolume = nil;
        if (url.path == nil || ![files isDeletableFileAtPath:url.path] ||
            ![url getResourceValue:&readOnlyVolume forKey:NSURLVolumeIsReadOnlyKey error:NULL] ||
            readOnlyVolume.boolValue) {
            return 0;
        }
        return [files URLForDirectory:NSTrashDirectory inDomain:NSUserDomainMask
                     appropriateForURL:url create:NO error:NULL] != nil;
    }
}

int32_t typologue_macos_trash_file(const char *path) {
    @autoreleasepool {
        NSURL *url = archiveURL(path);
        if (url == nil) return 0;

        NSError *error = nil;
        if (![[NSFileManager defaultManager] trashItemAtURL:url resultingItemURL:NULL error:&error]) {
            fprintf(stderr, "could not move the selected resource archive to the trash (macOS error %ld)\n",
                    (long)error.code);
            return 0;
        }
        return 1;
    }
}
