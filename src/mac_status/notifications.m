#import <UserNotifications/UserNotifications.h>

#import "bridge.h"

static NSString *const notification_id_key = @"org.mactivity.diagnosis.notification-id";

static NSString *identifier(NSNumber *number) {
    return [@"mactivity-diagnosis-" stringByAppendingString:number.stringValue];
}

static NSNumber *diagnosis_id(UNNotification *notification) {
    UNNotificationRequest *request = notification.request;
    id value = request.content.userInfo[notification_id_key];
    if (![value isKindOfClass:NSNumber.class]) return nil;
    return [request.identifier isEqualToString:identifier(value)] ? value : nil;
}

static void emit_on_main(uint64_t token, int32_t code, uint64_t value) {
    dispatch_async(dispatch_get_main_queue(), ^{
        mactivity_status_event(token, code, value);
    });
}

@interface MactivityNotificationDelegate : NSObject <UNUserNotificationCenterDelegate>
@property(nonatomic, readonly) uint64_t token;
- (instancetype)initWithToken:(uint64_t)token;
@end

@implementation MactivityNotificationDelegate
- (instancetype)initWithToken:(uint64_t)token {
    self = [super init];
    if (self) _token = token;
    return self;
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))complete {
    (void)center;
    complete(diagnosis_id(notification)
                 ? UNNotificationPresentationOptionList | UNNotificationPresentationOptionBanner
                 : UNNotificationPresentationOptionNone);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))complete {
    (void)center;
    if ([response.actionIdentifier isEqualToString:UNNotificationDefaultActionIdentifier]) {
        NSNumber *number = diagnosis_id(response.notification);
        if (number) emit_on_main(self.token, 0, number.unsignedLongLongValue);
    }
    complete();
}
@end

static MactivityNotificationDelegate *notification_delegate;
static UNUserNotificationCenter *delegate_center;

static int32_t notifications_center(UNUserNotificationCenter **center) {
    if (!NSThread.isMainThread) return MS_MAIN_THREAD;
    if (!mactivity_is_app_bundle()) return MS_NOT_APP_BUNDLE;
    if (!NSClassFromString(@"UNUserNotificationCenter")) return MS_FRAMEWORK_UNAVAILABLE;
    *center = UNUserNotificationCenter.currentNotificationCenter;
    return *center ? MS_OK : MS_FRAMEWORK_UNAVAILABLE;
}

static int32_t authorization(UNNotificationSettings *settings) {
    if (!settings) return MS_FAILED;
    switch (settings.authorizationStatus) {
        case UNAuthorizationStatusNotDetermined: return 0;
        case UNAuthorizationStatusDenied: return 1;
        case UNAuthorizationStatusAuthorized: return 2;
        case UNAuthorizationStatusProvisional: return 3;
        default: return MS_FAILED;
    }
}

static int32_t notification_failure(NSError *error) {
    return error.code == UNErrorCodeNotificationsNotAllowed && [error.domain isEqual:UNErrorDomain]
               ? MS_DENIED : MS_FAILED;
}

static void query(UNUserNotificationCenter *center, uint64_t token) {
    [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
        emit_on_main(token, authorization(settings), 0);
    }];
}

int32_t mactivity_notifications_query(uint64_t token) {
    @autoreleasepool {
        UNUserNotificationCenter *center = nil;
        int32_t status = notifications_center(&center);
        if (status == MS_OK) query(center, token);
        return status;
    }
}

int32_t mactivity_notifications_authorize(uint64_t token) {
    @autoreleasepool {
        UNUserNotificationCenter *center = nil;
        int32_t status = notifications_center(&center);
        if (status != MS_OK) return status;
        [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert
                               completionHandler:^(BOOL granted, NSError *error) {
            if (error) {
                emit_on_main(token, notification_failure(error), 0);
            } else if (!granted) {
                emit_on_main(token, 1, 0);
            } else {
                dispatch_async(dispatch_get_main_queue(), ^{
                    query(center, token);
                });
            }
        }];
        return MS_OK;
    }
}

int32_t mactivity_notifications_send(uint64_t token, uint64_t notification_id, const char *title,
                                    const char *body) {
    @autoreleasepool {
        UNUserNotificationCenter *center = nil;
        int32_t status = notifications_center(&center);
        if (status != MS_OK) return status;
        NSString *headline = [NSString stringWithUTF8String:title];
        NSString *message = [NSString stringWithUTF8String:body];
        if (!headline.length || !message.length) return MS_INVALID_TEXT;
        NSNumber *number = @(notification_id);
        UNMutableNotificationContent *content = [UNMutableNotificationContent new];
        content.title = headline;
        content.body = message;
        content.userInfo = @{notification_id_key: number};
        UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:identifier(number)
                                                                                content:content
                                                                                trigger:nil];
        [center addNotificationRequest:request withCompletionHandler:^(NSError *error) {
            emit_on_main(token, error ? notification_failure(error) : MS_OK, 0);
        }];
        return MS_OK;
    }
}

int32_t mactivity_notifications_listen(uint64_t token) {
    @autoreleasepool {
        UNUserNotificationCenter *center = nil;
        int32_t status = notifications_center(&center);
        if (status != MS_OK) return status;
        if (notification_delegate || center.delegate) return MS_IN_USE;
        notification_delegate = [[MactivityNotificationDelegate alloc] initWithToken:token];
        delegate_center = center;
        center.delegate = notification_delegate;
        return MS_OK;
    }
}

void mactivity_notifications_stop(uint64_t token) {
    if (!NSThread.isMainThread || !notification_delegate || notification_delegate.token != token) return;
    @autoreleasepool {
        if (delegate_center.delegate == notification_delegate) delegate_center.delegate = nil;
        notification_delegate = nil;
        delegate_center = nil;
    }
}
