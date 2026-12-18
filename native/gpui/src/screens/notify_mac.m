#import <AppKit/AppKit.h>
#import <UserNotifications/UserNotifications.h>
#import <stdbool.h>
#import <string.h>

typedef void (*bp_notify_click_cb)(const char *url);
static bp_notify_click_cb g_click_cb = NULL;
static BOOL g_auth_requested = NO;

static BOOL bp_has_bundle_id(void) {
    NSString *bid = NSBundle.mainBundle.bundleIdentifier;
    return bid != nil && bid.length > 0;
}

static void bp_activate_app(void) {
    NSApplication *app = NSApp;
    if (!app) return;
    if ([app respondsToSelector:@selector(activate)]) {
        [app performSelector:@selector(activate)];
    } else {
        [app activateIgnoringOtherApps:YES];
    }
    for (NSWindow *win in app.windows) {
        if (win.isMiniaturized) [win deminiaturize:nil];
        if (win.canBecomeKeyWindow) {
            [win makeKeyAndOrderFront:nil];
            break;
        }
    }
}

@interface BPNotifyDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation BPNotifyDelegate
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completionHandler {
    (void)center;
    (void)notification;
    if (@available(macOS 11.0, *)) {
        completionHandler(UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList);
    } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        completionHandler(UNNotificationPresentationOptionAlert);
#pragma clang diagnostic pop
    }
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completionHandler {
    (void)center;
    NSDictionary *info = response.notification.request.content.userInfo;
    NSString *url = [info[@"url"] isKindOfClass:[NSString class]] ? info[@"url"] : @"";
    NSString *copyUrl = [url copy];
    dispatch_async(dispatch_get_main_queue(), ^{
        bp_activate_app();
        if (g_click_cb != NULL && copyUrl.length > 0) {
            const char *utf8 = [copyUrl UTF8String];
            if (utf8 != NULL) {
                g_click_cb(utf8);
            }
        }
        completionHandler();
    });
}
@end

static BPNotifyDelegate *bp_ensure_delegate(void) {
    static BPNotifyDelegate *delegate = nil;
    if (!bp_has_bundle_id()) return nil;
    if (!delegate) {
        delegate = [[BPNotifyDelegate alloc] init];
        UNUserNotificationCenter.currentNotificationCenter.delegate = delegate;
    }
    return delegate;
}

void bp_notify_mac_install(bp_notify_click_cb cb) {
    g_click_cb = cb;
    if (!bp_has_bundle_id()) return;
    if ([NSThread isMainThread]) {
        bp_ensure_delegate();
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            bp_ensure_delegate();
        });
    }
}

bool bp_notify_mac_show(const char *title, const char *body, const char *key, const char *url) {
    if (!bp_has_bundle_id()) return false;
    NSString *nsTitle = title ? [NSString stringWithUTF8String:title] : @"Backplane";
    NSString *nsBody = body ? [NSString stringWithUTF8String:body] : @"";
    NSString *nsKey = (key && key[0] != '\0') ? [NSString stringWithUTF8String:key] : NSUUID.UUID.UUIDString;
    NSString *nsUrl = url ? [NSString stringWithUTF8String:url] : @"";
    if (!nsTitle) nsTitle = @"Backplane";
    if (!nsBody) nsBody = @"";
    if (!nsKey) nsKey = NSUUID.UUID.UUIDString;
    if (!nsUrl) nsUrl = @"";

    dispatch_async(dispatch_get_main_queue(), ^{
        bp_ensure_delegate();
        UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
        void (^post)(void) = ^{
            UNMutableNotificationContent *content = [[UNMutableNotificationContent alloc] init];
            content.title = nsTitle;
            content.body = nsBody;
            content.userInfo = @{@"url": nsUrl, @"key": nsKey};
            UNNotificationRequest *req = [UNNotificationRequest requestWithIdentifier:nsKey content:content trigger:nil];
            [center addNotificationRequest:req withCompletionHandler:nil];
        };
        if (!g_auth_requested) {
            g_auth_requested = YES;
            [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert
                                  completionHandler:^(BOOL granted, NSError *error) {
                                      (void)error;
                                      if (granted) post();
                                  }];
        } else {
            post();
        }
    });
    return true;
}

bool bp_notify_mac_clear(const char *key) {
    if (!bp_has_bundle_id() || !key || key[0] == '\0') return false;
    NSString *nsKey = [NSString stringWithUTF8String:key];
    if (!nsKey || nsKey.length == 0) return false;
    dispatch_async(dispatch_get_main_queue(), ^{
        UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
        [center removeDeliveredNotificationsWithIdentifiers:@[nsKey]];
        [center removePendingNotificationRequestsWithIdentifiers:@[nsKey]];
    });
    return true;
}
