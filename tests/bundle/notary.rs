use super::{BundleSandbox, executable, plist_value, symlink};
use std::{fs, process::Output};

const ZIP_ID: &str = "c8329d85-61fa-4e2f-9acc-a98bf121fc7e";
const DMG_ID: &str = "da7804c5-93a2-4db8-bb83-78fb93873603";
const RAW_DETAIL: &str = "fixture-private-detail";

struct Reply<'a> {
    json: &'a str,
    code: u8,
}

const ACCEPTED_ZIP: Reply<'_> = Reply {
    json: r#"{"id":"c8329d85-61fa-4e2f-9acc-a98bf121fc7e","status":"Accepted"}"#,
    code: 0,
};
const ACCEPTED_DMG: Reply<'_> = Reply {
    json: r#"{"id":"da7804c5-93a2-4db8-bb83-78fb93873603","status":"Accepted"}"#,
    code: 0,
};

fn notarize(name: &str, zip: Reply<'_>, dmg: Reply<'_>) -> (BundleSandbox, Output) {
    let sandbox = BundleSandbox::distribution(name);
    let bin = sandbox.0.join("bin");
    symlink("/usr/bin/base64", bin.join("base64")).unwrap();
    for tool in ["codesign", "spctl"] {
        symlink("/usr/bin/true", bin.join(tool)).unwrap();
    }
    // Run the real app and DMG scripts with a plain bundle and no signing or disk image tools.
    fs::remove_file(bin.join("sh")).unwrap();
    executable(
        &bin.join("sh"),
        r#"#!/bin/sh
if [ "$1" = packaging/macos/build-app.sh ]; then unset SPARKLE_ARCHIVE; fi
exec /bin/sh "$@"
"#,
    );
    executable(&bin.join("openssl"), "#!/bin/sh\nprintf 'fixture\\n'\n");
    executable(
        &bin.join("security"),
        r#"#!/bin/sh
case "$1" in
    find-identity) printf '  1) ABCD "Developer ID Application: Fixture (397452Z366)"\n' ;;
    create-keychain|set-keychain-settings|unlock-keychain|list-keychains|import|set-key-partition-list|delete-keychain) ;;
    *) exit 99 ;;
esac
"#,
    );
    executable(
        &bin.join("hdiutil"),
        "#!/bin/sh\nfor image do :; done\nprintf 'fixture image' > \"$image\"\n",
    );
    executable(
        &bin.join("xcrun"),
        r#"#!/bin/sh
set -eu
case "$1 $2" in
    'stapler staple'|'stapler validate') exit 0 ;;
    'notarytool submit') ;;
    *) exit 99 ;;
esac
case "$3" in
    *.zip) response=zip; code=$FIXTURE_ZIP_CODE ;;
    *.dmg) response=dmg; code=$FIXTURE_DMG_CODE ;;
    *) exit 99 ;;
esac
/bin/cat "$TMPDIR/$response.json"
if [ "$code" != 0 ]; then
    printf 'fixture-private-detail (%s)\n' "$3" >&2
fi
exit "$code"
"#,
    );
    fs::write(sandbox.0.join("zip.json"), zip.json).unwrap();
    fs::write(sandbox.0.join("dmg.json"), dmg.json).unwrap();
    let previous = sandbox.0.join("appcast.xml");
    fs::write(
        &previous,
        r#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel>
<item><sparkle:version>1</sparkle:version></item></channel></rss>"#,
    )
    .unwrap();
    let output = sandbox
        .script("notarize-release.sh")
        .env("GITHUB_ACTIONS", "true")
        .env("RUNNER_ENVIRONMENT", "github-hosted")
        .env("RUNNER_TEMP", &sandbox.0)
        .env("PREVIOUS_APPCAST", &previous)
        .env("APPLE_CERTIFICATE_P12_BASE64", "YQ==")
        .env("APPLE_CERTIFICATE_PASSWORD", RAW_DETAIL)
        .env("APPLE_NOTARY_KEY_BASE64", "YQ==")
        .env("APPLE_NOTARY_KEY_ID", RAW_DETAIL)
        .env("APPLE_NOTARY_ISSUER_ID", RAW_DETAIL)
        .env("FIXTURE_ZIP_CODE", zip.code.to_string())
        .env("FIXTURE_DMG_CODE", dmg.code.to_string())
        .output()
        .unwrap();
    assert!(
        fs::read_dir(&sandbox.0).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("mactivity-signing.")),
        "{name}: signing staging must be removed"
    );
    (sandbox, output)
}

#[test]
fn failed_notarization_preserves_stage_and_recovery_fields_without_raw_output() {
    let mut issues = Vec::new();
    for (name, stage, reply, expected_exit, id, status) in [
        (
            "zip-wait-error",
            "ZIP",
            Reply {
                json: r#"{"id":"c8329d85-61fa-4e2f-9acc-a98bf121fc7e","message":"fixture-private-detail"}"#,
                code: 77,
            },
            77,
            Some(ZIP_ID),
            None,
        ),
        (
            "dmg-wait-error",
            "DMG",
            Reply {
                json: r#"{"id":"da7804c5-93a2-4db8-bb83-78fb93873603","status":"In Progress","message":"fixture-private-detail"}"#,
                code: 78,
            },
            78,
            Some(DMG_ID),
            Some("In Progress"),
        ),
        (
            "dmg-invalid",
            "DMG",
            Reply {
                json: r#"{"id":"da7804c5-93a2-4db8-bb83-78fb93873603","status":"Invalid","message":"fixture-private-detail"}"#,
                code: 0,
            },
            1,
            Some(DMG_ID),
            Some("Invalid"),
        ),
    ] {
        let (sandbox, output) = if stage == "ZIP" {
            notarize(name, reply, ACCEPTED_DMG)
        } else {
            notarize(name, ACCEPTED_ZIP, reply)
        };
        assert_eq!(output.status.code(), Some(expected_exit), "{name}");
        assert!(!sandbox.0.join("mactivity-dist").exists(), "{name}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let can_recover = stderr.lines().any(|line| {
            line.contains(stage)
                && id.is_none_or(|id| line.contains(id))
                && status.is_none_or(|status| line.contains(status))
        });
        if !can_recover {
            issues.push((name, "recovery fields missing"));
        }
        if stderr.contains(RAW_DETAIL)
            || stdout.contains(RAW_DETAIL)
            || stderr.contains(sandbox.0.to_str().unwrap())
        {
            issues.push((name, "raw notary diagnostics exposed"));
        }
        eprintln!("{name}: exit={expected_exit}, no distribution, recovery fields={can_recover}");
    }
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn malformed_notarization_cannot_publish_or_log_unvalidated_fields() {
    let mut issues = Vec::new();
    for (name, json) in [
        (
            "bad-id",
            r#"{"id":"fixture-private-detail","status":"Accepted"}"#,
        ),
        (
            "bad-status",
            r#"{"id":"c8329d85-61fa-4e2f-9acc-a98bf121fc7e","status":"fixture-private-detail"}"#,
        ),
        (
            "broken-json",
            r#"{"id":"fixture-private-detail","status":"Accepted""#,
        ),
    ] {
        let (sandbox, output) = notarize(name, Reply { json, code: 0 }, ACCEPTED_DMG);
        if output.status.success() || sandbox.0.join("mactivity-dist").exists() {
            issues.push((name, "malformed response allowed distribution"));
        }
        let stderr = String::from_utf8(output.stderr).unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        if !stderr.contains("ZIP") {
            issues.push((name, "failed stage missing"));
        }
        if stderr.contains(RAW_DETAIL) || stdout.contains(RAW_DETAIL) {
            issues.push((name, "unvalidated field exposed"));
        }
        eprintln!("{name}: exit={:?}", output.status.code());
    }
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn accepted_notarizations_publish_both_apple_receipts() {
    let (sandbox, output) = notarize("both-accepted", ACCEPTED_ZIP, ACCEPTED_DMG);
    assert!(output.status.success(), "exit={}", output.status);
    let dist = sandbox.0.join("mactivity-dist");
    for (receipt, id) in [
        ("notarization.json", ZIP_ID),
        ("dmg-notarization.json", DMG_ID),
    ] {
        assert_eq!(plist_value(&dist.join(receipt), "id"), id);
        assert_eq!(plist_value(&dist.join(receipt), "status"), "Accepted");
    }
    assert!(dist.join("SHA256SUMS").is_file());
}
