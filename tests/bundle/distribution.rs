#[path = "appcast.rs"]
mod appcast;
#[path = "notary.rs"]
mod notary;

use super::{BundleSandbox, plist_value, updates};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

fn executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn exits(command: &mut Command, code: i32) -> String {
    let output = command.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{command:?}: {stderr}");
    stderr.into_owned()
}

impl BundleSandbox {
    fn distribution(name: &str) -> Self {
        let sandbox = Self::new(name);
        // No fallback to the host's signing, disk image, network or launch tools.
        let bin = sandbox.0.join("bin");
        fs::create_dir(&bin).unwrap();
        for tool in [
            "/bin/cp",
            "/bin/ln",
            "/bin/mkdir",
            "/bin/mv",
            "/bin/rm",
            "/bin/sh",
            "/usr/bin/awk",
            "/usr/bin/basename",
            "/usr/bin/dirname",
            "/usr/bin/ditto",
            "/usr/bin/grep",
            "/usr/bin/iconutil",
            "/usr/bin/mktemp",
            "/usr/bin/plutil",
            "/usr/bin/python3",
            "/usr/bin/shasum",
            "/usr/bin/tr",
            "/usr/bin/wc",
        ] {
            symlink(tool, bin.join(Path::new(tool).file_name().unwrap())).unwrap();
        }
        exits(
            Command::new("/usr/bin/ditto")
                .arg("packaging/macos")
                .arg(sandbox.0.join("packaging/macos")),
            0,
        );
        fs::copy("Cargo.toml", sandbox.0.join("Cargo.toml")).unwrap();
        fs::create_dir_all(sandbox.release()).unwrap();
        executable(&sandbox.release().join("mactivity"), "fixture payload");
        sandbox
    }

    fn release(&self) -> PathBuf {
        self.0.join("build dir/aarch64-apple-darwin/release")
    }

    fn script(&self, script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .env_clear()
            .current_dir(&self.0)
            .env("PATH", self.0.join("bin"))
            .env("HOME", &self.0)
            .env("TMPDIR", &self.0)
            .env("CARGO_TARGET_DIR", self.0.join("build dir"))
            .env("BUILD_NUMBER", "42")
            .arg(Path::new("packaging/macos").join(script));
        command
    }
}

#[test]
fn dmg_invalid_inputs_exit_before_signing_or_staging_and_preserve_binaries() {
    #[derive(Debug)]
    enum Input {
        MissingSource,
        ExistingImage,
        DanglingImage,
    }
    let mut outcomes = Vec::new();
    for input in [
        Input::MissingSource,
        Input::ExistingImage,
        Input::DanglingImage,
    ] {
        let sandbox = BundleSandbox::distribution(&format!("dmg-guard-{input:?}"));
        let source = sandbox.release().join("Mactivity.app");
        let binary = source.join("Contents/MacOS/mactivity");
        let image = sandbox.0.join("existing.dmg");
        let target = sandbox.0.join("absent.dmg");
        match input {
            Input::MissingSource => {}
            Input::ExistingImage | Input::DanglingImage => {
                fs::create_dir_all(binary.parent().unwrap()).unwrap();
                executable(&binary, "assembled fixture payload");
            }
        }
        match input {
            Input::MissingSource => {}
            Input::ExistingImage => fs::write(&image, "previous image").unwrap(),
            Input::DanglingImage => symlink(&target, &image).unwrap(),
        }
        // Record boundary effects without access to real signing or image tools.
        let calls = sandbox.0.join("calls");
        fs::write(&calls, "").unwrap();
        executable(
            &sandbox.0.join("bin/codesign"),
            "#!/bin/sh\nprintf 'codesign\\n' >> \"$TMPDIR/calls\"\n",
        );
        fs::remove_file(sandbox.0.join("bin/mktemp")).unwrap();
        executable(
            &sandbox.0.join("bin/mktemp"),
            "#!/bin/sh\nprintf 'mktemp\\n' >> \"$TMPDIR/calls\"\nexec /usr/bin/mktemp \"$@\"\n",
        );
        executable(
            &sandbox.0.join("bin/hdiutil"),
            "#!/bin/sh\nprintf 'hdiutil\\n' >> \"$TMPDIR/calls\"\nexit 78\n",
        );

        let output = sandbox
            .script("build-dmg.sh")
            .arg(&source)
            .arg(&image)
            .arg("fixture")
            .output()
            .unwrap();

        let recorded = fs::read_to_string(&calls).unwrap();
        assert_eq!(
            fs::read_to_string(sandbox.release().join("mactivity")).unwrap(),
            "fixture payload",
            "{input:?}: release binary must remain untouched"
        );
        match input {
            Input::MissingSource => {
                assert!(!source.exists());
                assert!(!image.exists());
            }
            Input::ExistingImage | Input::DanglingImage => {
                assert_eq!(
                    fs::read_to_string(&binary).unwrap(),
                    "assembled fixture payload"
                );
                assert_eq!(
                    fs::metadata(&binary).unwrap().permissions().mode() & 0o777,
                    0o700
                );
                match input {
                    Input::ExistingImage => {
                        assert_eq!(fs::read_to_string(&image).unwrap(), "previous image");
                    }
                    Input::DanglingImage => {
                        assert_eq!(fs::read_link(&image).unwrap(), target);
                        assert!(!image.exists());
                    }
                    Input::MissingSource => unreachable!(),
                }
            }
        }
        eprintln!(
            "{input:?}: exit={:?}, calls={recorded:?}, binaries preserved; stderr={}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        outcomes.push((output.status.code(), recorded));
    }
    assert_eq!(
        outcomes,
        vec![(Some(1), String::new()); 3],
        "invalid DMG inputs must exit 1 before signing or staging"
    );
}

#[test]
fn local_install_layout_carries_the_app_without_sparkle_and_links_applications() {
    let sandbox = BundleSandbox::distribution("layout");
    symlink("/usr/bin/true", sandbox.0.join("bin/codesign")).unwrap();
    // Stop at the image boundary and inspect the real source tree, not an image.
    executable(
        &sandbox.0.join("bin/hdiutil"),
        r#"#!/bin/sh
set -eu
while [ "$1" != -srcfolder ]; do shift; done
mv "$2" "$TMPDIR/layout"
exit 78
"#,
    );
    exits(&mut sandbox.script("build-app.sh"), 0);
    let image = sandbox.0.join("test.dmg");
    exits(
        sandbox
            .script("build-dmg.sh")
            .arg(sandbox.release().join("Mactivity.app"))
            .arg(&image)
            .arg("fixture"),
        78,
    );

    let layout = sandbox.0.join("layout");
    assert_eq!(
        fs::read_link(layout.join("Applications")).unwrap(),
        Path::new("/Applications")
    );
    let contents = layout.join("Mactivity.app/Contents");
    let plist = contents.join("Info.plist");
    assert_eq!(plist_value(&plist, "CFBundleVersion"), "42");
    let binary = contents
        .join("MacOS")
        .join(plist_value(&plist, "CFBundleExecutable"));
    assert_eq!(fs::read_to_string(binary).unwrap(), "fixture payload");
    updates::check_plain(&contents);
}

#[test]
fn failed_verification_preserves_previous_app_and_removes_staging() {
    let sandbox = BundleSandbox::distribution("verification");
    let release = sandbox.release();
    let previous = release.join("Mactivity.app");
    fs::create_dir(&previous).unwrap();
    fs::write(previous.join("payload"), "previous").unwrap();
    executable(
        &sandbox.0.join("bin/codesign"),
        "#!/bin/sh\nif [ \"$1\" = --verify ]; then exit 79; fi\n",
    );

    exits(&mut sandbox.script("build-app.sh"), 79);

    assert_eq!(
        fs::read_to_string(previous.join("payload")).unwrap(),
        "previous"
    );
    assert_eq!(fs::read_dir(release).unwrap().count(), 2);
}

#[test]
fn invalid_sparkle_inputs_stop_assembly_before_publication() {
    let sandbox = BundleSandbox::distribution("sparkle");
    let archive = sandbox.0.join("untrusted.tar.xz");
    fs::write(&archive, "not the pinned archive").unwrap();
    for (feed, key, reason) in [
        ("http://example.org/feed", "", "HTTPS"),
        ("https://user@example.org/feed", "", "HTTPS"),
        ("https://example.org/feed#part", "", "HTTPS"),
        (
            "https://example.org/feed\nhttps://other.org/feed",
            "",
            "HTTPS",
        ),
        ("", "YQ==", "32-byte"),
        ("", "", "pinned official"),
    ] {
        let error = exits(
            sandbox
                .script("build-app.sh")
                .env("SPARKLE_ARCHIVE", &archive)
                .env("MACTIVITY_SPARKLE_FEED_URL", feed)
                .env("MACTIVITY_SPARKLE_PUBLIC_KEY", key),
            1,
        );
        assert!(error.contains(reason), "{feed:?} {key:?}: {error}");
        assert!(!sandbox.release().join("Mactivity.app").exists());
    }
}

#[test]
fn notarization_requires_a_newer_build_and_valid_feed_before_signing_credentials() {
    let sandbox = BundleSandbox::distribution("notarization");
    let previous = sandbox.0.join("appcast.xml");
    let feed = |builds: &[&str]| {
        let mut xml = String::from(
            r#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle" version="2.0"><channel>"#,
        );
        for build in builds {
            xml.push_str(&format!(
                "<item><sparkle:version>{build}</sparkle:version></item>"
            ));
        }
        xml + "</channel></rss>"
    };

    let missing = feed(&["1"]).replace("<item>", "<item/><item>");
    let foreign = feed(&["1"]).replace("andymatuschak", "example");
    // With no secrets, only an eligible release should reach the certificate check.
    let mut credential_requests = Vec::new();
    for (case, build, xml) in [
        ("newer", "2", feed(&["1"])),
        ("numeric increase", "10", feed(&["9"])),
        ("duplicate", "1", feed(&["1"])),
        ("regression", "2", feed(&["1", "10"])),
        ("non-integer", "2", feed(&["1.5"])),
        ("non-numeric", "2", feed(&["invalid"])),
        ("leading zero", "2", feed(&["01"])),
        ("signed", "2", feed(&["+1"])),
        ("exponent", "2", feed(&["1e0"])),
        ("whitespace", "2", feed(&["1\n"])),
        ("invalid candidate", "02", feed(&["1"])),
        ("missing build", "2", missing),
        ("wrong namespace", "2", foreign),
        ("empty build", "2", feed(&[""])),
        ("malformed XML", "2", String::from("<rss><channel>")),
        ("empty channel", "2", feed(&[])),
        ("empty file", "2", String::new()),
    ] {
        fs::write(&previous, xml).unwrap();
        let error = exits(
            sandbox
                .script("notarize-release.sh")
                .env("GITHUB_ACTIONS", "true")
                .env("RUNNER_ENVIRONMENT", "github-hosted")
                .env("RUNNER_TEMP", &sandbox.0)
                .env("PREVIOUS_APPCAST", &previous)
                .env("BUILD_NUMBER", build),
            1,
        );
        eprintln!("{case} (build {build}): {error}");
        if error.contains("APPLE_CERTIFICATE_P12_BASE64") {
            credential_requests.push(case);
        }
    }
    assert_eq!(
        credential_requests,
        ["newer", "numeric increase"],
        "only a build above every published integer may reach signing credentials"
    );
}

#[test]
fn appcast_rejects_wrong_release_filename_digest_and_unpinned_tools() {
    let sandbox = BundleSandbox::distribution("appcast");
    let output = sandbox.0.join("feed");
    let archive = sandbox.0.join("untrusted.tar.xz");
    fs::write(&archive, "not the pinned archive").unwrap();
    let zip = sandbox.0.join("Mactivity-1.2.3-mac-arm64.zip");
    fs::write(&zip, b"abc").unwrap();
    let legacy = sandbox.0.join("Mactivity-1.2.3-macOS-arm64.zip");
    fs::copy(&zip, &legacy).unwrap();
    // SHA-256 of the three fixture bytes; neither input should ever be unpacked.
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let wrong = "0".repeat(64);
    for (file, hash, reason) in [
        (&legacy, digest, "Mactivity-1.2.3-mac-arm64.zip"),
        (&zip, wrong.as_str(), "supplied SHA-256"),
        (&zip, digest, "pinned official"),
    ] {
        let error = exits(
            sandbox
                .script("prepare-appcast.sh")
                .arg(file)
                .args(["v1.2.3", hash])
                .arg(&archive)
                .arg(&output)
                .args(["", "false"]),
            1,
        );
        assert!(error.contains(reason), "{file:?}: {error}");
        assert!(!output.exists());
    }
}
