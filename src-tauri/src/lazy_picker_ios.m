#if defined(__APPLE__)
#import <TargetConditionals.h>
#endif

#if defined(__APPLE__) && TARGET_OS_IPHONE

#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>
#import <PhotosUI/PhotosUI.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

typedef void (*TeleDriveIosPickCallback)(const char *json_utf8, void *ctx);
typedef void (*TeleDriveIosPrepareCallback)(
    const char *path_utf8,
    long long size,
    const char *name_utf8,
    const char *mime_utf8,
    const char *error_utf8,
    void *ctx
);

@interface TeleDriveLazyPickerManager : NSObject <PHPickerViewControllerDelegate, UIAdaptivePresentationControllerDelegate>
@property (nonatomic, strong) NSMutableDictionary<NSString *, NSItemProvider *> *providers;
@property (nonatomic, assign) TeleDriveIosPickCallback pendingCallback;
@property (nonatomic, assign) void *pendingCtx;
+ (instancetype)shared;
- (UIViewController *)topViewController;
- (NSString *)tempDirForId:(NSString *)handleId;
- (NSString *)preferredTypeForProvider:(NSItemProvider *)provider;
- (NSString *)mimeForTypeIdentifier:(NSString *)typeId;
- (NSString *)extensionForTypeIdentifier:(NSString *)typeId;
@end

@implementation TeleDriveLazyPickerManager

+ (instancetype)shared {
    static TeleDriveLazyPickerManager *instance = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        instance = [[TeleDriveLazyPickerManager alloc] init];
        instance.providers = [NSMutableDictionary dictionary];
    });
    return instance;
}

- (UIViewController *)topViewController {
    UIWindow *keyWindow = nil;
    UIWindow *fallbackWindow = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:[UIWindowScene class]]) continue;
        UIWindowScene *windowScene = (UIWindowScene *)scene;
        if (!fallbackWindow) {
            fallbackWindow = windowScene.windows.firstObject;
        }
        if (scene.activationState != UISceneActivationStateForegroundActive) continue;
        for (UIWindow *window in windowScene.windows) {
            if (window.isKeyWindow) {
                keyWindow = window;
                break;
            }
        }
        if (!keyWindow) {
            keyWindow = windowScene.windows.firstObject;
        }
        if (keyWindow) break;
    }
    if (!keyWindow) {
        keyWindow = fallbackWindow;
    }
    UIViewController *top = keyWindow.rootViewController;
    while (top.presentedViewController) {
        top = top.presentedViewController;
    }
    return top;
}

- (NSString *)tempDirForId:(NSString *)handleId {
    return [[NSTemporaryDirectory()
        stringByAppendingPathComponent:@"teledrive_lazy_picker"]
        stringByAppendingPathComponent:handleId];
}

- (NSString *)preferredTypeForProvider:(NSItemProvider *)provider {
    NSArray<NSString *> *ids = provider.registeredTypeIdentifiers;
    if (ids.count == 0) {
        return UTTypeData.identifier;
    }
    // Prefer concrete image/video types over abstract data wrappers.
    for (NSString *tid in ids) {
        UTType *t = [UTType typeWithIdentifier:tid];
        if (t && ([t conformsToType:UTTypeImage] || [t conformsToType:UTTypeMovie])) {
            return tid;
        }
    }
    return ids.firstObject;
}

- (NSString *)mimeForTypeIdentifier:(NSString *)typeId {
    UTType *t = [UTType typeWithIdentifier:typeId];
    if (t && t.preferredMIMEType.length > 0) {
        return t.preferredMIMEType;
    }
    return @"application/octet-stream";
}

- (NSString *)extensionForTypeIdentifier:(NSString *)typeId {
    UTType *t = [UTType typeWithIdentifier:typeId];
    if (t && t.preferredFilenameExtension.length > 0) {
        return t.preferredFilenameExtension;
    }
    return @"bin";
}

- (void)finishWithJSONArray:(NSArray *)items {
    TeleDriveIosPickCallback cb = self.pendingCallback;
    void *ctx = self.pendingCtx;
    self.pendingCallback = NULL;
    self.pendingCtx = NULL;
    if (!cb) return;

    NSError *jsonError = nil;
    NSData *data = [NSJSONSerialization dataWithJSONObject:items options:0 error:&jsonError];
    if (jsonError || !data) {
        cb("[]", ctx);
        return;
    }
    NSString *jsonStr = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    cb(jsonStr ? jsonStr.UTF8String : "[]", ctx);
}

- (void)picker:(PHPickerViewController *)picker
    didFinishPicking:(NSArray<PHPickerResult *> *)results {
    // Dismiss the picker sheet IMMEDIATELY so control returns to TeleDrive in <100ms.
    // No image bytes are read or copied until each upload slot lazily calls prepare_photo.
    [picker dismissViewControllerAnimated:YES completion:nil];

    if (results.count == 0) {
        [self finishWithJSONArray:@[]];
        return;
    }

    NSMutableArray *payload = [NSMutableArray arrayWithCapacity:results.count];
    @synchronized(self.providers) {
        for (NSUInteger i = 0; i < results.count; i++) {
            PHPickerResult *res = results[i];
            NSItemProvider *provider = res.itemProvider;
            NSString *handleId = [NSUUID UUID].UUIDString;
            self.providers[handleId] = provider;

            NSString *typeId = [self preferredTypeForProvider:provider];
            NSString *mime = [self mimeForTypeIdentifier:typeId];
            NSString *ext = [self extensionForTypeIdentifier:typeId];
            NSString *suggested = provider.suggestedName;
            NSString *name = nil;
            if (suggested.length > 0) {
                name = suggested.pathExtension.length > 0
                    ? suggested
                    : [NSString stringWithFormat:@"%@.%@", suggested, ext];
            } else {
                name = [NSString stringWithFormat:@"media_%lu.%@", (unsigned long)(i + 1), ext];
            }

            [payload addObject:@{
                @"id": handleId,
                @"name": name,
                @"mime": mime,
            }];
        }
    }

    [self finishWithJSONArray:payload];
}

- (void)presentationControllerDidDismiss:(UIPresentationController *)presentationController {
    // Handle interactive swipe-down dismissal cleanly so JS never hangs.
    [self finishWithJSONArray:@[]];
}

@end

static BOOL teledrive_is_valid_handle_id(NSString *handleId) {
    if (!handleId || handleId.length == 0 || handleId.length > 128) return NO;
    static NSCharacterSet *disallowed = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        NSCharacterSet *allowed = [NSCharacterSet characterSetWithCharactersInString:
            @"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"];
        disallowed = [allowed invertedSet];
    });
    return [handleId rangeOfCharacterFromSet:disallowed].location == NSNotFound;
}

static void teledrive_sweep_stale_picker_dirs(TeleDriveLazyPickerManager *mgr) {
    NSString *base = [NSTemporaryDirectory() stringByAppendingPathComponent:@"teledrive_lazy_picker"];
    NSFileManager *fm = [NSFileManager defaultManager];
    NSArray<NSString *> *entries = [fm contentsOfDirectoryAtPath:base error:nil];
    if (entries.count == 0) return;
    NSDate *cutoff = [NSDate dateWithTimeIntervalSinceNow:-86400.0];
    NSSet<NSString *> *activeKeys = nil;
    @synchronized(mgr.providers) {
        activeKeys = [NSSet setWithArray:mgr.providers.allKeys];
    }
    for (NSString *name in entries) {
        if (!teledrive_is_valid_handle_id(name) || [activeKeys containsObject:name]) continue;
        NSString *dir = [base stringByAppendingPathComponent:name];
        NSDictionary *attrs = [fm attributesOfItemAtPath:dir error:nil];
        NSDate *mod = attrs[NSFileModificationDate];
        if (!mod || [mod compare:cutoff] == NSOrderedAscending) {
            [fm removeItemAtPath:dir error:nil];
        }
    }
}

void teledrive_ios_pick_photos(TeleDriveIosPickCallback callback, void *ctx) {
    dispatch_async(dispatch_get_main_queue(), ^{
        TeleDriveLazyPickerManager *mgr = [TeleDriveLazyPickerManager shared];
        teledrive_sweep_stale_picker_dirs(mgr);
        // Cancel any stale pending request cleanly.
        if (mgr.pendingCallback) {
            mgr.pendingCallback("[]", mgr.pendingCtx);
            mgr.pendingCallback = NULL;
            mgr.pendingCtx = NULL;
        }

        UIViewController *topVC = [mgr topViewController];
        if (!topVC || topVC.isBeingDismissed || topVC.presentedViewController != nil) {
            if (callback) callback("[]", ctx);
            return;
        }

        PHPickerConfiguration *config = [[PHPickerConfiguration alloc] init];
        config.selectionLimit = 0; // unlimited multi-selection
        // Avoid transcoding HEIC/ProRes/slow-mo during export for faster lazy staging.
        config.preferredAssetRepresentationMode = PHPickerConfigurationAssetRepresentationModeCurrent;
        config.filter = nil; // photos & videos

        PHPickerViewController *picker = [[PHPickerViewController alloc] initWithConfiguration:config];
        picker.delegate = mgr;
        picker.presentationController.delegate = mgr;
        mgr.pendingCallback = callback;
        mgr.pendingCtx = ctx;

        [topVC presentViewController:picker animated:YES completion:nil];
    });
}

void teledrive_ios_prepare_photo(
    const char *id_utf8,
    TeleDriveIosPrepareCallback callback,
    void *ctx
) {
    if (!id_utf8 || !callback) {
        if (callback) callback(NULL, 0, NULL, NULL, "Invalid handle id", ctx);
        return;
    }

    NSString *handleId = [NSString stringWithUTF8String:id_utf8];
    if (!teledrive_is_valid_handle_id(handleId)) {
        callback(NULL, 0, NULL, NULL, "Invalid handle id", ctx);
        return;
    }
    TeleDriveLazyPickerManager *mgr = [TeleDriveLazyPickerManager shared];
    NSItemProvider *provider = nil;
    @synchronized(mgr.providers) {
        provider = mgr.providers[handleId];
    }

    if (!provider) {
        callback(NULL, 0, NULL, NULL, "Media handle expired or released", ctx);
        return;
    }

    NSFileManager *fm = [NSFileManager defaultManager];
    NSString *dir = [mgr tempDirForId:handleId];
    if ([fm fileExistsAtPath:dir]) {
        NSArray<NSString *> *existing = [fm contentsOfDirectoryAtPath:dir error:nil];
        if (existing.count > 0) {
            NSString *existingName = existing.firstObject;
            NSString *existingPath = [dir stringByAppendingPathComponent:existingName];
            BOOL isDir = NO;
            if ([fm fileExistsAtPath:existingPath isDirectory:&isDir] && !isDir) {
                NSDictionary *attrs = [fm attributesOfItemAtPath:existingPath error:nil];
                long long fsize = [attrs fileSize];
                NSString *typeId = [mgr preferredTypeForProvider:provider];
                NSString *mime = [mgr mimeForTypeIdentifier:typeId];
                callback(existingPath.UTF8String, fsize, existingName.UTF8String, mime.UTF8String, NULL, ctx);
                return;
            }
        }
    }

    NSString *typeId = [mgr preferredTypeForProvider:provider];
    NSString *mime = [mgr mimeForTypeIdentifier:typeId];
    NSString *ext = [mgr extensionForTypeIdentifier:typeId];

    [provider loadFileRepresentationForTypeIdentifier:typeId
                                    completionHandler:^(NSURL *url, NSError *error) {
        if (error || !url) {
            NSString *msg = error ? error.localizedDescription : @"Failed to load media representation";
            callback(NULL, 0, NULL, NULL, msg.UTF8String, ctx);
            return;
        }

        // Guard against post-release race: do not recreate temp dir or orphan file if released in flight.
        BOOL stillActive = NO;
        @synchronized(mgr.providers) {
            stillActive = (mgr.providers[handleId] != nil);
        }
        if (!stillActive) {
            callback(NULL, 0, NULL, NULL, "Photo handle was released", ctx);
            return;
        }

        NSFileManager *localFm = [[NSFileManager alloc] init];
        NSError *mkdirErr = nil;
        [localFm createDirectoryAtPath:dir withIntermediateDirectories:YES attributes:nil error:&mkdirErr];
        if (mkdirErr) {
            callback(NULL, 0, NULL, NULL, mkdirErr.localizedDescription.UTF8String, ctx);
            return;
        }

        NSString *rawName = [url.lastPathComponent stringByReplacingOccurrencesOfString:@"/" withString:@"_"];
        if (rawName.length == 0 || [rawName isEqualToString:@"."] || [rawName isEqualToString:@".."]) {
            NSString *suggested = [provider.suggestedName stringByReplacingOccurrencesOfString:@"/" withString:@"_"];
            if ([suggested isEqualToString:@"."] || [suggested isEqualToString:@".."]) suggested = @"";
            rawName = suggested.length > 0
                ? (suggested.pathExtension.length > 0 ? suggested : [NSString stringWithFormat:@"%@.%@", suggested, ext])
                : [NSString stringWithFormat:@"media.%@", ext];
        }
        NSString *destPath = [dir stringByAppendingPathComponent:rawName];
        if ([localFm fileExistsAtPath:destPath]) {
            [localFm removeItemAtPath:destPath error:nil];
        }

        NSError *copyErr = nil;
        // APFS copyItemAtURL clones immediately without duplicating bytes on modern iOS.
        [localFm copyItemAtURL:url toURL:[NSURL fileURLWithPath:destPath] error:&copyErr];
        if (copyErr) {
            callback(NULL, 0, NULL, NULL, copyErr.localizedDescription.UTF8String, ctx);
            return;
        }

        // Re-check after copy to prevent orphan files if released concurrently.
        BOOL activeAfterCopy = NO;
        @synchronized(mgr.providers) {
            activeAfterCopy = (mgr.providers[handleId] != nil);
        }
        if (!activeAfterCopy) {
            [localFm removeItemAtPath:dir error:nil];
            callback(NULL, 0, NULL, NULL, "Photo handle was released", ctx);
            return;
        }

        NSDictionary *attrs = [localFm attributesOfItemAtPath:destPath error:nil];
        long long fileSize = attrs ? [attrs fileSize] : 0;
        callback(destPath.UTF8String, fileSize, rawName.UTF8String, mime.UTF8String, NULL, ctx);
    }];
}

void teledrive_ios_release_photo(const char *id_utf8) {
    if (!id_utf8) return;
    NSString *handleId = [NSString stringWithUTF8String:id_utf8];
    if (!teledrive_is_valid_handle_id(handleId)) return;
    TeleDriveLazyPickerManager *mgr = [TeleDriveLazyPickerManager shared];
    BOOL removed = NO;
    @synchronized(mgr.providers) {
        if (mgr.providers[handleId] != nil) {
            [mgr.providers removeObjectForKey:handleId];
            removed = YES;
        }
    }
    if (removed) {
        NSString *dir = [mgr tempDirForId:handleId];
        [[NSFileManager defaultManager] removeItemAtPath:dir error:nil];
    }
}

#else
// Non-iOS stub keeps clangd/editor diagnostics clean outside the iOS SDK.
typedef int teledrive_lazy_picker_ios_non_ios_tu;
#endif
