#import <Sparkle/SPUStandardUpdaterController.h>
#import <Sparkle/SPUUpdater.h>

#include <stdbool.h>

static SPUStandardUpdaterController *controller;

__attribute__((visibility("default")))
bool mactivity_updater_start(void) {
    if (![NSThread isMainThread]) {
        return false;
    }
    if (controller != nil) {
        return true;
    }
    NSBundle *bundle = [NSBundle mainBundle];
    id feed = [bundle objectForInfoDictionaryKey:@"SUFeedURL"];
    id publicKey = [bundle objectForInfoDictionaryKey:@"SUPublicEDKey"];
    if (![feed isKindOfClass:[NSString class]] || ![publicKey isKindOfClass:[NSString class]]) {
        return false;
    }
    NSURLComponents *url = [NSURLComponents componentsWithString:feed];
    NSData *key = [[NSData alloc] initWithBase64EncodedString:publicKey options:0];
    if (![url.scheme isEqualToString:@"https"] || url.host.length == 0 ||
        url.user != nil || url.password != nil || url.fragment != nil || key.length != 32) {
        return false;
    }
    controller = [[SPUStandardUpdaterController alloc] initWithUpdaterDelegate:nil
                                                            userDriverDelegate:nil];
    return controller != nil;
}

__attribute__((visibility("default")))
void mactivity_updater_check(void) {
    if ([NSThread isMainThread] && controller.updater.canCheckForUpdates) {
        [controller checkForUpdates:nil];
    }
}
