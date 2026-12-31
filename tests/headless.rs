// Reuse the binary's private views and fixtures without starting its native app.
// The ordinary #[test] functions are not entry points in this custom harness.
#![allow(dead_code, unused_imports)]
include!("../src/main.rs");

#[cfg(debug_assertions)]
fn main() {
    let target = std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into());
    let root = PathBuf::from(target).join("headless-qa");
    std::fs::create_dir_all(&root).unwrap();
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let output = root.join(id.to_string());
    std::fs::create_dir(&output).expect("create a fresh capture directory");
    println!("Headless screenshots: {}", output.display());
    dashboard::visual_regression::capture(&output);

    let png_names = |dir: &std::path::Path| {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| {
                std::path::Path::new(name)
                    .extension()
                    .is_some_and(|ext| ext == "png")
            })
            .collect();
        names.sort();
        names
    };
    let expected = png_names(std::path::Path::new("src/dashboard/visual_regression"));
    assert!(!expected.is_empty());
    assert_eq!(png_names(&output), expected);
    println!("Captured {} screenshots with system fonts.", expected.len());
}

#[cfg(not(debug_assertions))]
fn main() {
    panic!("Headless QA requires debug fixtures");
}
