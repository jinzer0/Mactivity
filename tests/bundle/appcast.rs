use super::{BundleSandbox, exits};
use std::fs;

fn feed(version: &str) -> String {
    format!(
        r#"<rss xmlns:s="http://www.andymatuschak.org/xml-namespaces/sparkle" version="2.0">
        <channel><item><s:version>9</s:version>
        <s:shortVersionString>{version}</s:shortVersionString>
        </item></channel></rss>"#
    )
}

#[test]
fn preflight_requires_a_strictly_newer_cargo_version_and_complete_feed() {
    let sandbox = BundleSandbox::distribution("preflight");
    let previous = sandbox.0.join("published.xml");
    let missing = feed("1.2.9").replace("shortVersionString", "title");
    let duplicate = feed("1.2.9").replace("<item>", "<item><s:version>1</s:version>");
    let equal = feed("1.2.9").replace(">9<", ">10<");
    for (candidate, xml, status) in [
        ("1.3.0", feed("1.2.9"), 0),
        ("2.0.0", feed("1.12.9"), 0),
        ("1.2.10", feed("1.2.9"), 0),
        ("1.2.9", feed("1.2.9"), 1),
        ("1.2.9", feed("1.2.10"), 1),
        ("1.3.0", feed("1.12.9"), 1),
        ("1.3.0", feed("1.2"), 1),
        ("1.3.0-rc.1", feed("1.2.9"), 1),
        ("1.3.0", feed(""), 1),
        ("1.3.0", missing, 1),
        ("1.3.0", duplicate, 1),
        ("1.3.0", equal, 1),
    ] {
        fs::write(
            sandbox.0.join("Cargo.toml"),
            format!("[package]\nname = \"mactivity\"\nversion = \"{candidate}\"\n"),
        )
        .unwrap();
        fs::write(&previous, xml).unwrap();
        exits(
            sandbox
                .script("check-appcast.sh")
                .arg(&previous)
                .args(["10", "release"]),
            status,
        );
    }
}

#[test]
fn repair_requires_exactly_one_matching_build_and_new_builds_compare_exactly() {
    let sandbox = BundleSandbox::distribution("repair");
    let previous = sandbox.0.join("published.xml");
    let xml = feed("1.2.9").replace(">9<", ">9007199254740992<");
    fs::write(&previous, xml).unwrap();
    for (build, mode, status) in [
        ("9007199254740992", "repair", 0),
        ("9007199254740993", "repair", 1),
        ("9007199254740993", "new", 0),
        ("9007199254740992", "new", 1),
    ] {
        exits(
            sandbox
                .script("check-appcast.sh")
                .arg(&previous)
                .args([build, mode]),
            status,
        );
    }
    let duplicate = feed("1.2.9").replace("<item>", "<item><s:version>9</s:version></item><item>");
    fs::write(&previous, duplicate).unwrap();
    exits(
        sandbox
            .script("check-appcast.sh")
            .arg(&previous)
            .args(["9", "repair"]),
        1,
    );
}
