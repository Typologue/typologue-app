#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

typedef void (*StudyDocumentComplete)(void *, int32_t, const char *, void *);
typedef int32_t (*CheckResourceIdentity)(const void *, const char *);

// Keep these flags in sync with document.rs. Zero selects a study backup.
enum {
    LanguagePack = 1,
    TranslationModel = 2,
};

@interface TypologueResourceAccess : NSObject
@property(nonatomic, strong, readonly) NSURL *url;
- (instancetype)initWithScopedURL:(NSURL *)url;
@end

@implementation TypologueResourceAccess

- (instancetype)initWithScopedURL:(NSURL *)url {
    self = [super init];
    if (self != nil) _url = url;
    return self;
}

- (void)dealloc {
    [_url stopAccessingSecurityScopedResource];
}

@end

@interface TypologueStudyPicker : NSObject <UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate>
@property StudyDocumentComplete complete;
@property void *context;
@property BOOL opening;
@property BOOL tracksOriginal;
- (void)sceneDisconnected:(NSNotification *)notification;
@end

static TypologueStudyPicker *activePicker;

static void readSelectedDocument(NSURL *url, BOOL tracksOriginal, void *context,
                                 StudyDocumentComplete complete) {
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        BOOL scoped = [url startAccessingSecurityScopedResource];
        TypologueResourceAccess *access = scoped && tracksOriginal
            ? [[TypologueResourceAccess alloc] initWithScopedURL:url] : nil;
        __block BOOL called = NO;
        NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
        [coordinator coordinateReadingItemAtURL:url options:0 error:NULL byAccessor:^(NSURL *readable) {
            const char *path = readable.isFileURL ? readable.fileSystemRepresentation : NULL;
            void *original = NULL;
            if (path != NULL && access != nil && [NSFileManager.defaultManager isDeletableFileAtPath:readable.path]) {
                original = (__bridge_retained void *)access;
            }
            called = YES;
            complete(context, path != NULL ? 1 : -1, path, original);
        }];
        if (scoped && access == nil) [url stopAccessingSecurityScopedResource];
        if (!called) complete(context, -1, NULL, NULL);
    });
}

void typologue_ios_release_resource_original(void *original) {
    @autoreleasepool {
        __unused TypologueResourceAccess *access = (__bridge_transfer TypologueResourceAccess *)original;
    }
}

int32_t typologue_ios_trash_resource_original(void *original, const void *identity, CheckResourceIdentity check) {
    @autoreleasepool {
        TypologueResourceAccess *access = (__bridge TypologueResourceAccess *)original;
        __block BOOL trashed = NO;
        NSError *coordinationError = nil;
        NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
        [coordinator coordinateWritingItemAtURL:access.url options:NSFileCoordinatorWritingForDeleting
                                          error:&coordinationError byAccessor:^(NSURL *writable) {
            const char *path = writable.isFileURL ? writable.fileSystemRepresentation : NULL;
            if (path != NULL && check(identity, path)) {
                NSError *trashError = nil;
                trashed = [NSFileManager.defaultManager trashItemAtURL:writable resultingItemURL:NULL error:&trashError];
                if (trashError != nil) {
                    NSLog(@"Could not move the selected resource archive to Trash (%@ %ld)",
                          trashError.domain, (long)trashError.code);
                }
            }
        }];
        if (coordinationError != nil) {
            NSLog(@"Could not coordinate moving the selected resource archive to Trash (%@ %ld)",
                  coordinationError.domain, (long)coordinationError.code);
        }
        return trashed ? 1 : 0;
    }
}

@implementation TypologueStudyPicker

- (void)finish:(int32_t)result reading:(NSURL *)url {
    if (activePicker != self) return;
    [NSNotificationCenter.defaultCenter removeObserver:self];
    StudyDocumentComplete complete = self.complete;
    void *context = self.context;
    BOOL tracksOriginal = self.tracksOriginal;
    activePicker = nil;
    if (url != nil) readSelectedDocument(url, tracksOriginal, context, complete);
    else complete(context, result, NULL, NULL);
}

- (void)documentPickerWasCancelled:(__unused UIDocumentPickerViewController *)controller {
    [self finish:0 reading:nil];
}

- (void)documentPicker:(__unused UIDocumentPickerViewController *)controller
didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    if (urls.count != 1 || (self.opening && !urls.firstObject.isFileURL)) {
        [self finish:-1 reading:nil];
        return;
    }
    [self finish:1 reading:self.opening ? urls.firstObject : nil];
}

- (void)presentationControllerDidDismiss:(__unused UIPresentationController *)controller {
    [self finish:0 reading:nil];
}

- (void)sceneDisconnected:(__unused NSNotification *)notification {
    [self finish:0 reading:nil];
}

@end

static UIViewController *availableParent(void *controller) {
    if (!NSThread.isMainThread || activePicker != nil) return nil;
    UIViewController *parent = (__bridge UIViewController *)controller;
    if (parent.viewIfLoaded.window == nil || parent.presentedViewController != nil ||
        UIApplication.sharedApplication.applicationState == UIApplicationStateBackground) {
        return nil;
    }
    return parent;
}

static void presentPicker(UIViewController *parent, UIDocumentPickerViewController *picker,
                          BOOL opening, BOOL tracksOriginal, void *context, StudyDocumentComplete complete) {
    if (picker == nil) {
        complete(context, -1, NULL, NULL);
        return;
    }
    picker.directoryURL = [NSFileManager.defaultManager URLForDirectory:NSDocumentDirectory
                                                              inDomain:NSUserDomainMask
                                                     appropriateForURL:nil
                                                                create:YES
                                                                 error:NULL];

    TypologueStudyPicker *delegate = [TypologueStudyPicker new];
    delegate.complete = complete;
    delegate.context = context;
    delegate.opening = opening;
    delegate.tracksOriginal = tracksOriginal;
    activePicker = delegate;
    picker.delegate = delegate;
    UIWindowScene *scene = parent.view.window.windowScene;
    if (scene != nil) {
        [NSNotificationCenter.defaultCenter addObserver:delegate
                                              selector:@selector(sceneDisconnected:)
                                                  name:UISceneDidDisconnectNotification
                                                object:scene];
    }
    [parent presentViewController:picker animated:YES completion:nil];
    picker.presentationController.delegate = delegate;
}

void typologue_ios_save_export(void *controller, const char *path, size_t pathLength,
                              void *context, StudyDocumentComplete complete) {
    UIViewController *parent = availableParent(controller);
    NSString *filename = [[NSString alloc] initWithBytes:path length:pathLength encoding:NSUTF8StringEncoding];
    if (parent == nil || filename.length == 0) {
        complete(context, -1, NULL, NULL);
        return;
    }
    NSURL *source = [NSURL fileURLWithPath:filename isDirectory:NO];
    UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc]
        initForExportingURLs:@[source] asCopy:YES];
    presentPicker(parent, picker, NO, NO, context, complete);
}

void typologue_ios_open_document(void *controller, uint32_t resourceTypes,
                                 void *context, StudyDocumentComplete complete) {
    UIViewController *parent = availableParent(controller);
    if (parent == nil) {
        complete(context, -1, NULL, NULL);
        return;
    }
    NSMutableArray<UTType *> *types = [NSMutableArray array];
    if (resourceTypes == 0) [types addObject:UTTypeZIP];
    if ((resourceTypes & LanguagePack) != 0) {
        UTType *type = [UTType typeWithIdentifier:@"org.typologue.desktop.language-pack"];
        if (type == nil) {
            complete(context, -1, NULL, NULL);
            return;
        }
        [types addObject:type];
    }
    if ((resourceTypes & TranslationModel) != 0) {
        // The dedicated TAR constant requires iOS 18.
        UTType *tarType = [UTType typeWithFilenameExtension:@"tar" conformingToType:UTTypeArchive];
        if (tarType == nil) {
            complete(context, -1, NULL, NULL);
            return;
        }
        [types addObject:tarType];
        UTType *ggufType = [UTType typeWithIdentifier:@"org.typologue.desktop.gguf-model"];
        if (ggufType == nil) {
            ggufType = [UTType typeWithFilenameExtension:@"gguf" conformingToType:UTTypeData];
        }
        if (ggufType != nil) [types addObject:ggufType];
    }
    UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc]
        initForOpeningContentTypes:types asCopy:NO];
    picker.allowsMultipleSelection = NO;
    presentPicker(parent, picker, YES, resourceTypes != 0, context, complete);
}
