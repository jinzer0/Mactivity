use super::plist_value;
use std::{env, path::Path, process::Command};

const BRIDGE: &str = "Frameworks/MactivityUpdater.dylib";
const FRAMEWORK: &str = "Frameworks/Sparkle.framework";

// Set MACTIVITY_EXPECT_SPARKLE=1 for the official updater variant, 0 for local.
// Never infer the expected variant from the files being checked.
pub(super) fn check_assembled(app: &Path) {
    let contents = app.join("Contents");
    match env::var("MACTIVITY_EXPECT_SPARKLE").as_deref() {
        Ok("1") => check_sparkle(&contents),
        Ok("0") | Err(env::VarError::NotPresent) => check_plain(&contents),
        other => panic!("expected MACTIVITY_EXPECT_SPARKLE=0 or 1, got {other:?}"),
    }
}

const POLICY: &[(&str, &str)] = &[
    ("SUEnableAutomaticChecks", "true"),
    ("SUScheduledCheckInterval", "86400"),
    ("SURequireSignedFeed", "true"),
    ("SUVerifyUpdateBeforeExtraction", "true"),
    ("SUSignedFeedFailureExpirationInterval", "0"),
    ("SUAllowsPackageUpdates", "false"),
];

pub(super) fn check_plain(contents: &Path) {
    for path in [BRIDGE, FRAMEWORK] {
        assert!(
            !contents.join(path).try_exists().unwrap(),
            "unexpected {path}"
        );
    }
    let keys = ["SUFeedURL", "SUPublicEDKey"]
        .into_iter()
        .chain(POLICY.iter().map(|&(key, _)| key));
    for key in keys {
        let output = Command::new("/usr/bin/plutil")
            .args(["-type", key])
            .arg(contents.join("Info.plist"))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "unexpected {key}");
    }
}

fn check_sparkle(contents: &Path) {
    let plist = contents.join("Info.plist");
    let template = Path::new("packaging/macos/Info.plist");
    for key in ["SUFeedURL", "SUPublicEDKey"] {
        assert_eq!(
            plist_value(&plist, key),
            plist_value(template, key),
            "{key}"
        );
    }
    for &(key, expected) in POLICY {
        assert_eq!(plist_value(&plist, key), expected, "{key}");
    }
    let build = plist_value(&plist, "CFBundleVersion");
    assert!(
        !build.is_empty() && !build.starts_with('0') && build.bytes().all(|b| b.is_ascii_digit()),
        "invalid appcast build: {build}"
    );
    assert!(!plist_value(&plist, "LSMinimumSystemVersion").is_empty());
    assert!(contents.join("Resources/Sparkle-LICENSE.txt").is_file());

    // Verify the executable payloads reachable through the shipped symlinks.
    let framework = contents.join(FRAMEWORK);
    let bridge = contents.join(BRIDGE);
    for binary in [
        bridge.clone(),
        framework.join("Sparkle"),
        framework.join("Autoupdate"),
        framework.join("Updater.app/Contents/MacOS/Updater"),
        framework.join("XPCServices/Installer.xpc/Contents/MacOS/Installer"),
        framework.join("XPCServices/Downloader.xpc/Contents/MacOS/Downloader"),
    ] {
        let status = Command::new("/usr/bin/lipo")
            .arg(&binary)
            .args(["-verify_arch", "arm64"])
            .status()
            .unwrap();
        assert!(status.success(), "missing arm64 payload: {binary:?}");
    }

    // Exercise the loader contract without dlopen, starting Sparkle or using the feed.
    let symbols = Command::new("/usr/bin/nm")
        .args(["-arch", "arm64", "-gUj"])
        .arg(&bridge)
        .output()
        .unwrap();
    assert!(symbols.status.success(), "{symbols:?}");
    let exports = String::from_utf8(symbols.stdout).unwrap();
    for symbol in ["_mactivity_updater_start", "_mactivity_updater_check"] {
        assert!(
            exports.lines().any(|line| line == symbol),
            "missing {symbol}"
        );
    }
}
