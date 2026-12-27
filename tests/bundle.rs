#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

#[path = "bundle/distribution.rs"]
mod distribution;
#[path = "bundle/updates.rs"]
mod updates;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

fn bundle() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    root.join(target)
        .join("aarch64-apple-darwin/release/Mactivity.app")
}

fn plist_value(plist: &Path, key: &str) -> String {
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(plist)
        .output()
        .expect("plutil must be available on the bundle verification host");
    assert!(
        output.status.success(),
        "cannot read {key}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("bundle metadata must be UTF-8")
        .trim_end_matches('\n')
        .to_owned()
}

struct BundleSandbox(PathBuf);

impl BundleSandbox {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("mactivity-bundle-{name}-{}", std::process::id()));
        fs::create_dir(&path).expect("create a fresh test-owned bundle sandbox");
        Self(path)
    }
}

impl Drop for BundleSandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove only this test-owned bundle sandbox");
    }
}

#[test]
#[ignore = "C13: requires the assembled arm64 release bundle"]
fn bundle_metadata_resolves_the_packaged_executable_and_icon() {
    let app = bundle();
    let plist = app.join("Contents/Info.plist");

    // This is the shipped macOS install payload contract, not source inspection.
    for (key, expected) in [
        ("CFBundlePackageType", "APPL"),
        ("CFBundleExecutable", "mactivity"),
        ("CFBundleDisplayName", "Mactivity"),
        ("CFBundleIdentifier", "local.mactivity.Mactivity"),
        ("CFBundleIconFile", "Mactivity.icns"),
        ("CFBundleShortVersionString", env!("CARGO_PKG_VERSION")),
    ] {
        assert_eq!(plist_value(&plist, key), expected, "{key}");
    }
    assert!(!plist_value(&plist, "CFBundleVersion").is_empty());
    let executable = app
        .join("Contents/MacOS")
        .join(plist_value(&plist, "CFBundleExecutable"));
    let metadata = fs::metadata(executable).expect("declared executable must exist");
    assert!(metadata.is_file());
    assert_ne!(metadata.permissions().mode() & 0o111, 0);
    let icon = app
        .join("Contents/Resources")
        .join(plist_value(&plist, "CFBundleIconFile"));
    assert!(
        fs::metadata(icon)
            .expect("declared icon resource must exist")
            .is_file()
    );
    updates::check_assembled(&app);
}

#[test]
#[ignore = "C13: requires the assembled arm64 release bundle"]
fn bundle_icon_is_a_decodable_icns_resource() {
    let icon = bundle().join("Contents/Resources/Mactivity.icns");
    let sandbox = BundleSandbox::new("icon");

    let output = Command::new("/usr/bin/iconutil")
        .args(["-c", "iconset", "-o"])
        .arg(sandbox.0.join("Mactivity.iconset"))
        .arg(icon)
        .output()
        .expect("iconutil must be available on the bundle verification host");

    assert!(
        output.status.success(),
        "packaged icon must decode: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "C13: requires the assembled arm64 release bundle"]
fn bundle_executable_contains_only_arm64() {
    let executable = bundle().join("Contents/MacOS/mactivity");

    let output = Command::new("/usr/bin/lipo")
        .arg("-archs")
        .arg(executable)
        .output()
        .expect("lipo must be available on the bundle verification host");

    assert!(
        output.status.success(),
        "packaged executable must be Mach-O: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "arm64");
}

#[test]
#[ignore = "C13: requires the assembled arm64 release bundle"]
fn bundle_release_rejects_debug_fixture_with_exit_two() {
    let executable = bundle().join("Contents/MacOS/mactivity");

    let output = Command::new(executable)
        .args(["--qa-fixture", "cpu40"])
        .output()
        .expect("the real packaged executable must be runnable");

    assert_eq!(
        output.status.code(),
        Some(2),
        "release must reject the debug fixture before opening a window"
    );
}

#[test]
#[ignore = "C13: exercises native bundle rejection in an isolated temporary directory"]
fn bundle_native_launch_rejects_a_missing_bundle() {
    let sandbox = BundleSandbox::new("missing");
    let missing = sandbox.0.join("Missing.app");

    assert_native_launch_status(&sandbox, &missing, FILE_NOT_FOUND);
}

#[test]
#[ignore = "C13: requires real bundle metadata and exercises isolated native rejection"]
fn bundle_native_launch_rejects_a_wrong_executable_path() {
    let sandbox = BundleSandbox::new("invalid");
    let invalid = sandbox.0.join("Invalid.app");
    fs::create_dir_all(invalid.join("Contents/MacOS")).unwrap();
    fs::create_dir_all(invalid.join("Contents/Resources")).unwrap();
    fs::copy(
        bundle().join("Contents/MacOS/mactivity"),
        invalid.join("Contents/MacOS/mactivity"),
    )
    .expect("retain the real executable to isolate the wrong plist path");
    fs::copy(
        bundle().join("Contents/Resources/Mactivity.icns"),
        invalid.join("Contents/Resources/Mactivity.icns"),
    )
    .expect("retain the real icon to isolate the wrong plist path");
    let plist = invalid.join("Contents/Info.plist");
    fs::copy(bundle().join("Contents/Info.plist"), &plist)
        .expect("use the real bundle metadata as the invalid-path control");
    let edit = Command::new("/usr/bin/plutil")
        .args([
            "-replace",
            "CFBundleExecutable",
            "-string",
            "missing-executable",
        ])
        .arg(&plist)
        .output()
        .unwrap();
    assert!(
        edit.status.success(),
        "prepare the isolated invalid executable path: {}",
        String::from_utf8_lossy(&edit.stderr)
    );

    // LaunchServices must reject this input; no installed bundle is modified.
    assert_native_launch_status(&sandbox, &invalid, NO_EXECUTABLE);
}

#[test]
#[ignore = "C13: requires real bundle resources and exercises isolated native rejection"]
fn bundle_native_launch_rejects_a_missing_executable_resource() {
    let sandbox = BundleSandbox::new("missing-executable");
    let invalid = sandbox.0.join("MissingExecutable.app");
    fs::create_dir_all(invalid.join("Contents/MacOS")).unwrap();
    fs::create_dir_all(invalid.join("Contents/Resources")).unwrap();
    fs::copy(
        bundle().join("Contents/Info.plist"),
        invalid.join("Contents/Info.plist"),
    )
    .expect("retain the real metadata for the missing executable control");
    fs::copy(
        bundle().join("Contents/Resources/Mactivity.icns"),
        invalid.join("Contents/Resources/Mactivity.icns"),
    )
    .expect("retain the real icon for the missing executable control");

    assert_native_launch_status(&sandbox, &invalid, NO_EXECUTABLE);
}

const FILE_NOT_FOUND: i32 = -43; // fnfErr
const NO_EXECUTABLE: i32 = -10827; // kLSNoExecutableErr

fn assert_native_launch_status(sandbox: &BundleSandbox, app: &Path, expected: i32) {
    // `open` collapses unrelated failures to exit 1 and may hide the reason in localized text.
    const LAUNCH: &str = r#"
import CoreServices
import Foundation

let url = URL(fileURLWithPath: CommandLine.arguments[1]) as CFURL
var request = LSLaunchURLSpec(appURL: Unmanaged.passUnretained(url), itemURLs: nil,
    passThruParams: nil, launchFlags: [.newInstance, .dontSwitch, .dontAddToRecents], asyncRefCon: nil)
print(withExtendedLifetime(url) { LSOpenFromURLSpec(&request, nil) })
"#;
    let output = Command::new("/usr/bin/swift")
        .arg("-module-cache-path")
        .arg(sandbox.0.join("swift-cache"))
        .args(["-e", LAUNCH])
        .arg(app)
        .output()
        .expect("run the LaunchServices status probe with the macOS toolchain");
    assert!(
        output.status.success(),
        "LaunchServices probe failed for {app:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = String::from_utf8_lossy(&output.stdout);
    assert_eq!(status.trim().parse(), Ok(expected), "{app:?}: {status:?}");
}
