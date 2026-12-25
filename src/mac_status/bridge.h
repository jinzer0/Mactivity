#pragma once

#import <Foundation/Foundation.h>
#include <stdbool.h>
#include <stdint.h>

// Negative values are errors. Successful status values are operation-specific.
enum {
    MS_OK = 0,
    MS_MAIN_THREAD = -1,
    MS_NOT_APP_BUNDLE = -2,
    MS_UNSUPPORTED_OS = -3,
    MS_FRAMEWORK_UNAVAILABLE = -4,
    MS_UNAVAILABLE = -5,
    MS_IN_USE = -6,
    MS_INVALID_TEXT = -7,
    MS_DENIED = -8,
    MS_FAILED = -9,
};

void mactivity_status_event(uint64_t token, int32_t code, uint64_t value);

int32_t mactivity_status_check_thread(void);
int32_t mactivity_status_render(uint64_t token, const char *title, const char *detail,
                               bool mini_open, bool create);
void mactivity_status_remove(uint64_t token);
int32_t mactivity_login_status(void);
int32_t mactivity_login_set(bool enabled);

int32_t mactivity_notifications_query(uint64_t token);
int32_t mactivity_notifications_authorize(uint64_t token);
int32_t mactivity_notifications_send(uint64_t token, uint64_t id, const char *title,
                                    const char *body);
int32_t mactivity_notifications_listen(uint64_t token);
void mactivity_notifications_stop(uint64_t token);

static inline bool mactivity_is_app_bundle(void) {
    NSBundle *bundle = NSBundle.mainBundle;
    return [bundle.bundleURL.pathExtension.lowercaseString isEqualToString:@"app"] &&
           [[bundle objectForInfoDictionaryKey:@"CFBundlePackageType"] isEqual:@"APPL"] &&
           bundle.bundleIdentifier.length != 0 && bundle.executableURL != nil;
}
