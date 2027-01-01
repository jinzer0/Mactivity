//! Check the destination first, then compare real production paint. Rust's test
//! workers can't construct MacPlatform (main thread only), so use GPUI's fixed
//! test text metrics without glyphs. Icons, paths and quads use real Metal.
mod destinations;

use super::{ConsentSettings, DashboardView, MenuSettings, mini::MiniView};
use crate::{
    fixtures::{FixtureKind, FixtureStream},
    live::LiveFeed,
    preferences::diagnosis::MenuMetric,
    runtime::MonitorSession,
};
use gpui_kit::{
    AnyWindowHandle, AppContext, Bounds, Entity, HeadlessAppContext, Image, ImageFormat,
    NoopTextSystem, WindowBounds, WindowOptions,
    assets::AllAssets,
    component::{Theme, ThemeMode},
    platform::current_headless_renderer,
    px, size,
    test::TestWindowExt,
};
use mactivity::{mac_status::LoginStatus, metrics::Stamp};
use std::{fs, path::Path, sync::Arc, time::Duration};

// Allow minor channel rounding and isolated antialiasing differences. Keep the
// budget absolute: even a single missing 8pt legend dot covers ~200 pixels at 2x.
const CHANNEL_TOLERANCE: u8 = 6;
const PIXEL_BUDGET: usize = 48;

const THEMES: [(&str, ThemeMode); 2] = [("light", ThemeMode::Light), ("dark", ThemeMode::Dark)];

// Baselines use fixed metrics. The standalone main-thread harness can also
// render the same scenarios with macOS fonts, without changing the baselines.
#[derive(Clone, Copy)]
enum Output<'a> {
    Baseline,
    Screenshots {
        directory: &'a Path,
        fixed_metrics: bool,
    },
}

#[allow(dead_code)] // Called only by the standalone tests/headless.rs target.
pub(crate) fn capture(directory: &Path, fixed_metrics: bool) {
    let output = Output::Screenshots {
        directory,
        fixed_metrics,
    };
    if !fixed_metrics {
        let minimum = directory.join("minimum");
        fs::create_dir(&minimum).expect("create minimum window capture folder");
        minimum_window(&minimum);
    }
    overview(output);
    mini(output);
    destinations(output);
}

fn headless(mode: ThemeMode, output: Output<'_>) -> HeadlessAppContext {
    let mut cx = HeadlessAppContext::with_platform(
        match output {
            Output::Baseline
            | Output::Screenshots {
                fixed_metrics: true,
                ..
            } => Arc::new(NoopTextSystem::new()),
            Output::Screenshots { .. } => gpui_kit::platform::current_platform(true).text_system(),
        },
        Arc::new(AllAssets),
        current_headless_renderer,
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        DashboardView::bind_keys(cx);
        Theme::change(mode, None, cx);
        cx.set_reduce_motion(true);
    });
    cx
}

fn dashboard(
    cx: &mut HeadlessAppContext,
    (width, height): (u16, u16),
    feed: Option<&LiveFeed>,
) -> (AnyWindowHandle, Entity<DashboardView>) {
    cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(f32::from(width)), px(f32::from(height))),
                ))),
                focus: false,
                show: false,
                ..Default::default()
            },
            cx,
            |window, cx| {
                cx.new(|cx| {
                    DashboardView::new(window, cx)
                        .with_history(feed.map(|feed| feed.session().clone()))
                })
            },
        )
    })
    .expect("open virtual dashboard with headless Metal")
}

#[test]
fn overview_matches_offscreen_pixels() {
    overview(Output::Baseline);
}

fn overview(output: Output<'_>) {
    let mut failures = Vec::new();
    for (name, mode) in THEMES {
        for (viewport, kind) in [
            ((1100, 720), FixtureKind::Cpu40),
            ((720, 600), FixtureKind::Cpu40),
            ((1100, 900), FixtureKind::EighteenCores),
        ] {
            let mut cx = headless(mode, output);
            let (handle, view) = dashboard(&mut cx, viewport, None);
            let mut fixture = FixtureStream::new(kind);
            let start = cx.background_executor().now();
            for second in 0..=60 {
                let sample = fixture.sample(Stamp {
                    at: start + Duration::from_secs(second),
                    epoch: 1,
                });
                assert!(sample.is_ok(), "fixture failed at second {second}");
                cx.update(|cx| {
                    view.update(cx, |view, cx| view.update_snapshot(Arc::new(sample), cx))
                });
            }
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                assert!(window.find("overview-CPU").visible());
                assert!(window.try_find("interval-settings").is_none());
                if kind == FixtureKind::EighteenCores {
                    assert!(window.find("core-fill-17").visible());
                    assert!(window.find("power-flow").visible());
                }
            })
            .expect("paint overview");
            let prefix = if kind == FixtureKind::EighteenCores {
                format!("cores18-{name}")
            } else {
                name.to_owned()
            };
            failures.extend(check(output, &mut cx, handle, (&prefix, viewport)));
        }
    }
    assert_matches(&failures);
}

#[test]
fn destinations_match_offscreen_pixels() {
    destinations(Output::Baseline);
}

fn destinations(output: Output<'_>) {
    let mut failures = Vec::new();
    for (name, mode) in THEMES {
        for (viewport, destinations) in destinations::CASES {
            let mut cx = headless(mode, output);
            let (feed, publish) = LiveFeed::manual();
            let (handle, view) = dashboard(&mut cx, viewport, Some(&feed));
            apply_fixture_preferences(&mut cx, &view);
            destinations::publish_history(&mut cx, &view, publish);
            for destination in destinations {
                destination.open(&mut cx, handle);
                let prefix = format!("{}-{name}", destination.name());
                failures.extend(check(output, &mut cx, handle, (&prefix, viewport)));
            }
        }
    }
    assert_matches(&failures);
}

fn apply_fixture_preferences(cx: &mut HeadlessAppContext, view: &Entity<DashboardView>) {
    cx.update(|cx| {
        view.update(cx, |view, cx| {
            view.report_menu(MenuSettings::new(true, MenuMetric::Memory, true), cx);
            view.report_consent(
                ConsentSettings::new(Ok(LoginStatus::Disabled), false, Some(true))
                    .with_alert(false, true, ""),
                cx,
            );
        });
    });
}

fn minimum_window(directory: &Path) {
    const VIEWPORT: (u16, u16) = (720, 600);
    let output = Output::Screenshots {
        directory,
        fixed_metrics: false,
    };
    for (theme, mode) in THEMES {
        let mut cx = headless(mode, output);
        let (feed, publish) = LiveFeed::manual();
        let (handle, view) = dashboard(&mut cx, VIEWPORT, Some(&feed));
        apply_fixture_preferences(&mut cx, &view);
        destinations::publish_history(&mut cx, &view, publish);
        let capture = |cx: &mut HeadlessAppContext, page: &str| {
            let _ = check(output, cx, handle, (&format!("{page}-{theme}"), VIEWPORT));
        };
        cx.update_window(handle, |_, win, cx| {
            win.render_frame(cx);
            for id in ["overview-CPU", "overview-GPU", "overview-RAM"] {
                assert_fits(win, id);
            }
        })
        .expect("paint dashboard");
        capture(&mut cx, "dashboard");
        cx.update_window(handle, |_, win, cx| {
            win.click("open-dashboard-settings", cx);
            assert_fits(win, "interval-1000");
        })
        .expect("paint settings");
        capture(&mut cx, "settings");
        cx.update_window(handle, |_, win, cx| win.press("escape", cx))
            .expect("close settings");
        for (page, shortcut, ids) in [
            ("cpu", "cmd-2", &["cpu-device-usage", "app-search"][..]),
            ("gpu", "cmd-3", &["gpu-device-usage"]),
            ("ram", "cmd-4", &["ram-capacity-percent", "app-search"]),
            (
                "battery",
                "cmd-5",
                &[
                    "power-current-input",
                    "power-current-consumption",
                    "power-current-battery",
                ],
            ),
            ("network", "cmd-6", &["network-receive", "network-send"]),
        ] {
            cx.update_window(handle, |_, win, cx| {
                win.press(shortcut, cx);
                for id in ids {
                    assert_fits(win, id);
                }
            })
            .expect("paint resource page");
            capture(&mut cx, page);
        }
        cx.update_window(handle, |_, win, cx| {
            win.press("cmd-7", cx);
            let capacity = win
                .within("storage-volume-1")
                .find("storage-volume-capacity");
            assert!(capacity.visible() && capacity.bounds().bottom() <= win.viewport_size().height);
        })
        .expect("paint storage");
        capture(&mut cx, "storage");
    }
}

fn assert_fits(window: &gpui_kit::Window, id: &str) {
    let element = window.find(id.to_owned());
    let bounds = element.bounds();
    let viewport = window.viewport_size();
    assert!(
        element.visible() && bounds.right() <= viewport.width && bounds.bottom() <= viewport.height,
        "{id} outside minimum viewport: {bounds:?}"
    );
}

#[test]
fn mini_matches_offscreen_pixels() {
    mini(Output::Baseline);
}

fn mini(output: Output<'_>) {
    let mut failures = Vec::new();
    for (name, mode) in THEMES {
        let mut cx = headless(mode, output);
        let (feed, publish) = LiveFeed::manual();
        let handle = cx.update(|cx| {
            let monitor = MonitorSession::bind(feed, None, cx);
            cx.set_global(monitor);
            let (handle, _) = MiniView::open(cx).expect("open production mini");
            // MiniView syncs appearance when opening.
            Theme::change(mode, None, cx);
            handle
        });
        let stamp = Stamp {
            at: std::time::Instant::now(),
            epoch: 0,
        };
        publish(
            stamp,
            Arc::new(FixtureStream::new(FixtureKind::Cpu40).sample(stamp)),
        );
        cx.run_until_parked();
        // The text-only mini would be a flat background without glyphs.
        // Exercise both real button surfaces, one hover at a time.
        for (lane, id) in [
            ("cpu", "mini-cpu-leader:/Fixture/Browser.app"),
            ("ram", "mini-ram-leader:/Fixture/Editor.app"),
        ] {
            cx.update_window(handle, |_, win, cx| {
                win.hover(id, cx);
                assert_eq!(win.find("mini-cpu").value(), Some("40%"));
                assert_eq!(win.find("mini-ram").value(), Some("50%"));
                assert!(win.find(id).visible());
            })
            .expect("paint mini leader");
            let prefix = format!("mini-{lane}-{name}");
            failures.extend(check(output, &mut cx, handle, (&prefix, (340, 204))));
        }
        cx.update(|cx| assert!(cx.global_mut::<MonitorSession>().finish()));
    }
    assert_matches(&failures);
}

fn assert_matches(failures: &[String]) {
    assert!(
        failures.is_empty(),
        "more than {PIXEL_BUDGET} pixels outside ±{CHANNEL_TOLERANCE}: {failures:?}"
    );
}

fn check(
    output: Output<'_>,
    cx: &mut HeadlessAppContext,
    handle: AnyWindowHandle,
    (name, (width, height)): (&str, (u16, u16)),
) -> Option<String> {
    let image = cx.capture_screenshot(handle).expect("read Metal texture");
    let file = format!("{name}-{width}x{height}@2x.png");
    let path = format!("src/dashboard/visual_regression/{file}");
    let dimensions = (2 * u32::from(width), 2 * u32::from(height));
    assert_eq!(image.dimensions(), dimensions, "{path}");
    let background = image.get_pixel(0, 0);
    assert!(
        image
            .pixels()
            .filter(|pixel| *pixel != background)
            .nth(PIXEL_BUDGET)
            .is_some(),
        "{path}: blank paint"
    );
    if let Output::Screenshots {
        directory,
        fixed_metrics,
    } = output
    {
        if !fixed_metrics {
            assert!(
                !cx.text_system().all_font_names().is_empty(),
                "missing system fonts"
            );
        }
        image.save(directory.join(file)).expect("save headless PNG");
        return None;
    }
    let bytes = fs::read(&path).unwrap_or_else(|err| panic!("{path}: {err}"));
    let expected = Image::from_bytes(ImageFormat::Png, bytes)
        .to_image_data(cx.update(|cx| cx.svg_renderer()))
        .unwrap_or_else(|err| panic!("{path}: {err}"));
    let (w, h) = dimensions;
    assert_eq!(expected.size(0), size(w.into(), h.into()), "{path}");

    // GPUI decodes PNG into BGRA; Metal readback is RGBA.
    let pixels = expected.as_bytes(0).expect("PNG frame").as_chunks::<4>().0;
    let mut changed = 0;
    let mut first = None;
    for ((x, y, pixel), &[b, g, r, a]) in image.enumerate_pixels().zip(pixels) {
        if pixel
            .0
            .iter()
            .zip([r, g, b, a])
            .any(|(&actual, expected)| actual.abs_diff(expected) > CHANNEL_TOLERANCE)
        {
            changed += 1;
            first.get_or_insert((x, y));
        }
    }
    println!("{path}: {changed} pixels differ; first: {first:?}");
    (changed > PIXEL_BUDGET).then_some(path)
}
