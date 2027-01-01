#import <AppKit/AppKit.h>
#import <ServiceManagement/ServiceManagement.h>

#import "mac_status/bridge.h"

@interface MactivityStatusTarget : NSObject
@property(nonatomic) uint64_t token;
- (void)performMenuAction:(NSMenuItem *)sender;
@end

@implementation MactivityStatusTarget
- (void)performMenuAction:(NSMenuItem *)sender {
    uint64_t token = self.token;
    int32_t action = (int32_t)sender.tag;
    dispatch_async(dispatch_get_main_queue(), ^{
        mactivity_status_event(token, action, 0);
    });
}
@end

static NSStatusItem *status_item;
static MactivityStatusTarget *status_target;
static NSMenuItem *status_summary;
static NSMenuItem *status_detail;
static NSMenuItem *mini_action;

static NSMenuItem *add_action(NSMenu *menu, NSString *title, NSInteger tag) {
    NSMenuItem *item = [menu addItemWithTitle:title
                                     action:@selector(performMenuAction:)
                              keyEquivalent:@""];
    item.target = status_target;
    item.tag = tag;
    return item;
}

int32_t mactivity_status_check_thread(void) {
    return NSThread.isMainThread ? MS_OK : MS_MAIN_THREAD;
}

int32_t mactivity_status_render(uint64_t token, const char *title, const char *detail,
                               bool mini_open, bool create) {
    if (!NSThread.isMainThread) return MS_MAIN_THREAD;
    @autoreleasepool {
        NSString *label = [NSString stringWithUTF8String:title];
        NSString *explanation = detail ? [NSString stringWithUTF8String:detail] : nil;
        if (label.length == 0 || (detail && !explanation)) return MS_INVALID_TEXT;

        if (create) {
            if (!NSApp) return MS_UNAVAILABLE;
            if (status_item) return MS_IN_USE;
            NSStatusBar *bar = NSStatusBar.systemStatusBar;
            NSStatusItem *item = [bar statusItemWithLength:NSVariableStatusItemLength];
            if (!item.button || !item.visible) {
                if (item) [bar removeStatusItem:item];
                return MS_UNAVAILABLE;
            }

            status_item = item;
            status_target = [MactivityStatusTarget new];
            status_target.token = token;
            NSMenu *menu = [NSMenu new];
            menu.autoenablesItems = NO;
            status_summary = [menu addItemWithTitle:@"" action:NULL keyEquivalent:@""];
            status_summary.enabled = NO;
            status_detail = [menu addItemWithTitle:@"" action:NULL keyEquivalent:@""];
            status_detail.enabled = NO;
            [menu addItem:NSMenuItem.separatorItem];
            add_action(menu, @"대시보드 열기", 1);
            mini_action = add_action(menu, @"미니 창 열기", 2);
            add_action(menu, @"설정…", 3);
            [menu addItem:NSMenuItem.separatorItem];
            add_action(menu, @"Mactivity 종료", 4);
            item.menu = menu;
        } else if (!status_item.button || !status_item.visible || status_target.token != token) {
            return MS_UNAVAILABLE;
        }

        NSString *summary = [NSString stringWithFormat:@"Mactivity · %@", label];
        status_item.button.title = label;
        status_item.button.toolTip = explanation
            ? [NSString stringWithFormat:@"%@ · %@", summary, explanation]
            : summary;
        status_item.button.accessibilityLabel = summary;
        status_item.button.accessibilityHelp = explanation;
        status_summary.title = summary;
        status_detail.title = explanation ?: @"";
        status_detail.hidden = !explanation.length;
        mini_action.title = mini_open ? @"미니 창 닫기" : @"미니 창 열기";
        return MS_OK;
    }
}

void mactivity_status_remove(uint64_t token) {
    if (!NSThread.isMainThread || !status_item || status_target.token != token) return;
    @autoreleasepool {
        status_item.menu = nil;
        [NSStatusBar.systemStatusBar removeStatusItem:status_item];
        status_item = nil;
        status_summary = nil;
        status_detail = nil;
        mini_action = nil;
        status_target = nil;
    }
}

typedef enum { LoginRead, LoginEnable, LoginDisable } LoginCommand;

static int32_t login_status(SMAppService *service) API_AVAILABLE(macos(13.0)) {
    switch (service.status) {
        case SMAppServiceStatusNotRegistered: return 0;
        case SMAppServiceStatusEnabled: return 1;
        case SMAppServiceStatusRequiresApproval: return 2;
        case SMAppServiceStatusNotFound: return 3;
    }
    return MS_FAILED;
}

static int32_t login_operation(LoginCommand command) {
    if (!NSThread.isMainThread) return MS_MAIN_THREAD;
    @autoreleasepool {
        if (!mactivity_is_app_bundle()) return MS_NOT_APP_BUNDLE;
        if (@available(macOS 13.0, *)) {
            if (!NSClassFromString(@"SMAppService")) return MS_FRAMEWORK_UNAVAILABLE;
            SMAppService *service = SMAppService.mainAppService;
            if (!service) return MS_UNAVAILABLE;
            if (command == LoginRead) return login_status(service);

            NSError *error = nil;
            BOOL changed = command == LoginEnable ? [service registerAndReturnError:&error]
                                                  : [service unregisterAndReturnError:&error];
            if (changed ||
                (command == LoginEnable && error.code == kSMErrorAlreadyRegistered) ||
                (command == LoginDisable && error.code == kSMErrorJobNotFound)) {
                return login_status(service);
            }
            if (error.code == kSMErrorLaunchDeniedByUser) {
                int32_t observed = login_status(service);
                return observed == 2 ? observed : MS_DENIED;
            }
            return MS_FAILED;
        }
        return MS_UNSUPPORTED_OS;
    }
}

int32_t mactivity_login_status(void) {
    return login_operation(LoginRead);
}

int32_t mactivity_login_set(bool enabled) {
    return login_operation(enabled ? LoginEnable : LoginDisable);
}
