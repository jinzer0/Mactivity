// Reuse the binary's private views and fixtures without starting its native app.
// The ordinary #[test] functions are not entry points in this custom harness.
#![allow(dead_code, unused_imports)]
include!("../src/main.rs");

#[cfg(debug_assertions)]
fn main() {
    let mut args = std::env::args().skip(1);
    let fixed_metrics = match args.next().as_deref() {
        None => false,
        Some("--fixed-metrics") if args.next().is_none() => true,
        _ => panic!("usage: headless [--fixed-metrics]"),
    };
    let target = std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into());
    let root = PathBuf::from(target).join("headless-qa");
    std::fs::create_dir_all(&root).unwrap();
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let output = root.join(format!("{id}-{}", std::process::id()));
    std::fs::create_dir(&output).expect("create a fresh capture directory");
    println!("Headless screenshots: {}", output.display());
    dashboard::visual_regression::capture(&output, fixed_metrics);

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
    let fonts = if fixed_metrics {
        "fixed text metrics"
    } else {
        "system fonts"
    };
    println!("Captured {} screenshots with {fonts}.", expected.len());
    if !fixed_metrics {
        assert_eq!(png_names(&output.join("minimum")).len(), 16);
        println!("Also captured the eight first-screen layouts at 720×600 in both themes.");
    }
}

#[cfg(not(debug_assertions))]
fn main() {
    panic!("Headless QA requires debug fixtures");
}
