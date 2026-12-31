// allow: SIZE_OK - one executable bootstrap, retained Kit shell and entry regressions.
mod dashboard;
pub mod dashboard_model;
#[cfg(debug_assertions)]
pub mod fixtures;
mod live;
mod preferences;
mod runtime;
#[cfg(not(debug_assertions))]
mod updater;

use dashboard::DashboardView;
use gpui_kit::component::Theme;
#[cfg(debug_assertions)]
use gpui_kit::component::{
    ActiveTheme, IndexPath, h_flex,
    list::{List, ListDelegate, ListEvent, ListItem, ListState},
    v_flex,
};
use gpui_kit::*;
use live::LiveFeed;
use mactivity::sampling::SampleInterval;
use preferences::LockedIntervalPath;
use runtime::MonitorSession;
use std::{cell::Cell, io, path::PathBuf, process::ExitCode, rc::Rc};

gpui_kit::actions!(mactivity, [ReturnToApps, Quit, CheckForUpdates, ToggleMini]);
#[cfg(debug_assertions)]
gpui_kit::actions!(
    mactivity_qa,
    [NextQaSample, ResetQaSample, SustainedQaSample]
);

#[derive(Clone, Copy, Debug)]
enum Launch {
    Live,
    #[cfg(debug_assertions)]
    KitShell,
    #[cfg(debug_assertions)]
    Fixture(fixtures::FixtureKind),
}

#[cfg(debug_assertions)]
struct AppRow {
    id: &'static str,
    name: &'static str,
    detail: &'static str,
}

#[cfg(debug_assertions)]
struct Apps(&'static [AppRow]);

#[cfg(debug_assertions)]
impl ListDelegate for Apps {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.0.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let row = self.0.get(ix.row)?;
        Some(
            ListItem::new(row.id)
                .accessibility_label(row.name)
                .child(row.name),
        )
    }

    // The inspector reads ListState's selection; the delegate needs no second copy.
    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }
}

impl Launch {
    fn parse(args: &[std::ffi::OsString]) -> Option<Self> {
        match args {
            [] => Some(Self::Live),
            #[cfg(debug_assertions)]
            [flag, name] if flag == "--qa-fixture" && name == "kit-shell" => Some(Self::KitShell),
            #[cfg(debug_assertions)]
            [flag, name] if flag == "--qa-fixture" => {
                fixtures::FixtureKind::parse(name.to_str()?).map(Self::Fixture)
            }
            _ => None,
        }
    }
}

#[cfg(debug_assertions)]
impl Apps {
    fn fixture() -> Self {
        Self(&[
            AppRow {
                id: "notes",
                name: "노트",
                detail: "문서 편집 · 예시 앱",
            },
            AppRow {
                id: "canvas",
                name: "캔버스",
                detail: "그림 편집 · 예시 앱",
            },
        ])
    }
}

#[cfg(debug_assertions)]
struct Shell {
    apps: Entity<ListState<Apps>>,
    inspector: FocusHandle,
    _selection: Subscription,
}

#[cfg(debug_assertions)]
impl Shell {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let apps = cx.new(|cx| {
            let mut list = ListState::new(Apps::fixture(), window, cx);
            list.set_selected_index(Some(IndexPath::new(0)), window, cx);
            list.focus(window, cx);
            list
        });
        let inspector = cx.focus_handle().tab_stop(true);
        let selection = cx.subscribe_in(&apps, window, |this, _, event, window, cx| {
            if let ListEvent::Confirm(_) = event {
                this.inspector.focus(window, cx);
            }
            cx.notify();
        });
        Self {
            apps,
            inspector,
            _selection: selection,
        }
    }
}

#[cfg(debug_assertions)]
impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.apps.read(cx);
        let theme = cx.theme();
        let surface = v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground);
        let selected = list
            .selected_index()
            .and_then(|ix| list.delegate().0.get(ix.row));
        let title = selected.map_or("선택한 앱 없음", |row| row.name);
        let focused = list.focus_handle(cx).is_focused(window);
        let ring = theme.ring;
        let sidebar = v_flex()
            .w_56()
            .flex_shrink_0()
            .p_4()
            .gap_3()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(div().text_sm().child("앱 목록"))
            .child(
                div()
                    .flex_1()
                    .border_1()
                    .rounded(theme.radius)
                    .border_color(if focused { ring } else { theme.border })
                    .child(List::new(&self.apps)),
            );
        let panel = v_flex()
            .id("inspector")
            .role(Role::Group)
            .test_support()
            .track_focus(&self.inspector)
            .aria_label(title)
            .key_context("AppInspector")
            .on_action(cx.listener(|this, _: &ReturnToApps, window, cx| {
                this.apps.read(cx).focus_handle(cx).focus(window, cx);
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                this.inspector.focus(window, cx);
                cx.notify();
            }))
            .m_4()
            .p_4()
            .flex_1()
            .min_w_0()
            .gap_2()
            .border_1()
            .rounded(theme.radius)
            .border_color(theme.border)
            .focus(move |s| s.border_color(ring))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("앱 상세"),
            )
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(selected.map(|row| row.detail));
        surface
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .child(sidebar)
                    .child(panel),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .px_4()
                    .py_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("예시 데이터　·　↑ ↓ 앱 선택　·　Return 상세 보기　·　Esc 목록으로"),
            )
    }
}

fn initialize(cx: &mut App) {
    gpui_kit::init(cx);
    DashboardView::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("escape", ReturnToApps, Some("AppInspector")),
        KeyBinding::new("cmd-,", dashboard::ShowSettings, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-shift-m", ToggleMini, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.defer(MonitorSession::request_quit));
    cx.on_action(|_: &ToggleMini, cx| cx.defer(MonitorSession::toggle_mini));
    cx.on_action(|_: &dashboard::ShowSettings, cx| cx.defer(MonitorSession::show_settings));
    cx.on_action(|_: &dashboard::ShowDashboard, cx| {
        cx.defer(MonitorSession::open_dashboard_command)
    });
    cx.set_menus(menus(false, true));
}

fn menus(updates_available: bool, monitor_commands: bool) -> Vec<Menu> {
    let mut app_items = vec![MenuItem::action("설정…", dashboard::ShowSettings)];
    if updates_available {
        app_items.push(MenuItem::action("업데이트 확인…", CheckForUpdates));
    }
    if monitor_commands {
        app_items.push(MenuItem::action("미니 창 열기/닫기", ToggleMini));
    }
    app_items.extend([
        MenuItem::separator(),
        MenuItem::action("Mactivity 종료", Quit),
    ]);
    vec![
        Menu {
            name: "Mactivity".into(),
            disabled: false,
            items: app_items,
        },
        Menu {
            name: "이동".into(),
            disabled: false,
            items: vec![
                MenuItem::action("대시보드 열기", dashboard::ShowDashboard),
                MenuItem::action("CPU", dashboard::ShowCpu),
                MenuItem::action("GPU", dashboard::ShowGpu),
                MenuItem::action("RAM", dashboard::ShowRam),
                MenuItem::action("배터리", dashboard::ShowBattery),
                MenuItem::action("네트워크", dashboard::ShowNetwork),
                MenuItem::action("저장 공간", dashboard::ShowStorage),
            ],
        },
    ]
}

#[cfg(debug_assertions)]
fn bind_fixture_keys(cx: &mut App, session: live::LiveSession) {
    use fixtures::FixtureStep;
    const STEPS: [FixtureStep; 18] = [
        FixtureStep::Steady,
        FixtureStep::RankCrossover,
        FixtureStep::DeniedHelper,
        FixtureStep::Gap,
        FixtureStep::Steady,
        FixtureStep::ExitAndReuse,
        FixtureStep::MissingConsumption,
        FixtureStep::MismatchedPower,
        FixtureStep::ChangedConsumptionSource,
        FixtureStep::Rings(Some(0)),
        FixtureStep::Rings(Some(59)),
        FixtureStep::Rings(Some(60)),
        FixtureStep::Rings(Some(84)),
        FixtureStep::Rings(Some(85)),
        FixtureStep::Rings(Some(100)),
        FixtureStep::Rings(None),
        FixtureStep::UnreadableHelper,
        FixtureStep::NetworkRouteChanged,
    ];
    cx.bind_keys([
        KeyBinding::new("cmd-alt-n", NextQaSample, None),
        KeyBinding::new("cmd-alt-0", ResetQaSample, None),
    ]);
    let index = Rc::new(Cell::new(0_usize));
    let advance = index.clone();
    let next_session = session.clone();
    let example_task = Rc::new(std::cell::RefCell::new(None::<Task<()>>));
    let abandoned_example = example_task.clone();
    cx.on_action(move |_: &NextQaSample, _| {
        abandoned_example.replace(None);
        let next = (advance.get() + 1) % STEPS.len();
        advance.set(next);
        next_session.set_fixture_step(STEPS[next]);
        eprintln!("Mactivity QA fixture-step={:?}", STEPS[next]);
    });
    let mut items = vec![
        MenuItem::action("다음 표본 제어", NextQaSample),
        MenuItem::action("기본 표본으로", ResetQaSample),
    ];
    let sustained = Rc::new(Cell::new(false));
    if session.is_cpu40() {
        let example = session.clone();
        let sustained = sustained.clone();
        let pending = example_task.clone();
        cx.on_action(move |_: &SustainedQaSample, cx| {
            use preferences::diagnosis::StoreStatus;
            use std::time::Duration;
            pending.replace(None);
            if !example
                .diagnosis()
                .is_ok_and(|snapshot| snapshot.preferences.record_spikes)
            {
                sustained.set(true);
                example.sustained_example();
                return;
            }
            let example = example.clone();
            let sustained = sustained.clone();
            let timer = cx.background_executor().clone();
            pending.replace(Some(cx.spawn(async move |_| {
                while example.diagnosis().is_ok_and(|snapshot| {
                    snapshot.preferences.record_spikes
                        && snapshot.recording.is_none()
                        && matches!(snapshot.status, StoreStatus::Saving)
                }) {
                    timer.timer(Duration::from_millis(50)).await;
                }
                // The fixture's qualifying point is one second before recovery.
                // Start after the writer has established the consent UTC.
                timer.timer(Duration::from_secs(2)).await;
                sustained.set(true);
                example.sustained_example();
            })));
        });
        items.push(MenuItem::action("지속 부하 예시", SustainedQaSample));
    }
    cx.on_action(move |_: &ResetQaSample, _| {
        example_task.replace(None);
        index.set(0);
        session.set_fixture_step(FixtureStep::Steady);
        if sustained.replace(false) {
            session.wake();
        }
        eprintln!("Mactivity QA fixture-step=Steady");
    });
    let mut menus = menus(false, true);
    menus.push(Menu {
        name: "QA".into(),
        disabled: false,
        items,
    });
    cx.set_menus(menus);
}

fn window_options(shell: bool, cx: &App) -> WindowOptions {
    let (width, height, min_width, min_height) = if shell {
        (700., 320., 540., 260.)
    } else {
        let height = cx.primary_display().map_or(720., |display| {
            (f32::from(display.visible_bounds().size.height) - 64.).clamp(600., 900.)
        });
        (1100., height, 720., 600.)
    };
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Mactivity".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        window_min_size: Some(size(px(min_width), px(min_height))),
        ..Default::default()
    }
}

#[cfg(all(test, debug_assertions))]
fn open_dashboard(cx: &mut App) -> Option<(AnyWindowHandle, Entity<DashboardView>)> {
    open_dashboard_at(cx, SampleInterval::default(), false)
}

type DashboardOpener =
    fn(&mut App, SampleInterval, bool) -> Option<(AnyWindowHandle, Entity<DashboardView>)>;

fn open_dashboard_at(
    cx: &mut App,
    interval: SampleInterval,
    advanced: bool,
) -> Option<(AnyWindowHandle, Entity<DashboardView>)> {
    let history_session = cx
        .has_global::<MonitorSession>()
        .then(|| cx.global::<MonitorSession>().binding.session().clone());
    match gpui_kit::open_window(window_options(false, cx), cx, move |window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
        window
            .observe_window_appearance(|window, cx| {
                Theme::sync_system_appearance(Some(window), cx);
            })
            .detach();
        cx.new(|cx| {
            DashboardView::with_interval(interval, window, cx)
                .with_advanced(advanced)
                .with_history(history_session)
        })
    }) {
        Ok(opened) => Some(opened),
        Err(error) => {
            eprintln!("Mactivity 창을 열 수 없습니다: {error}");
            None
        }
    }
}

fn launch(cx: &mut App, mode: Launch, live: impl FnOnce(&mut App) -> bool) -> bool {
    initialize(cx);
    match mode {
        Launch::Live => live(cx),
        #[cfg(debug_assertions)]
        Launch::Fixture(kind) => {
            start_monitor(cx, None, |interval| LiveFeed::start_fixture(interval, kind))
        }
        #[cfg(debug_assertions)]
        Launch::KitShell => {
            cx.set_menus(menus(false, false));
            match gpui_kit::open_window(window_options(true, cx), cx, |window, cx| {
                cx.new(|cx| Shell::new(window, cx))
            }) {
                Ok(_) => true,
                Err(error) => {
                    eprintln!("Mactivity Kit 창을 열 수 없습니다: {error}");
                    false
                }
            }
        }
    }
}

struct IntervalConfig {
    interval: SampleInterval,
    path: io::Result<LockedIntervalPath>,
    diagnosis: Option<io::Result<runtime::diagnosis::Prepared>>,
    open: DashboardOpener,
    #[cfg(all(test, debug_assertions))]
    probe: Option<preferences::WriteProbe>,
}

impl IntervalConfig {
    fn load_live(path: io::Result<PathBuf>) -> io::Result<Self> {
        let config = Self::for_launch(path)?;
        if let Some(Ok(store)) = &config.diagnosis {
            store.retain_for_process()?;
        }
        Ok(config)
    }

    fn for_launch(path: io::Result<PathBuf>) -> io::Result<Self> {
        let config = Self::load(path);
        // Unavailable storage permits read-only monitoring. Contention does not.
        if let Err(error) = &config.path
            && error.kind() == io::ErrorKind::WouldBlock
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(config)
    }

    fn load(path: io::Result<PathBuf>) -> Self {
        let opened = path.and_then(|path| {
            let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
            // Claim the shared directory before even reading the interval.
            let store = runtime::diagnosis::Prepared::open(directory)?;
            Ok((path, store))
        });
        Self::load_opened(opened)
    }

    fn load_opened(opened: io::Result<(PathBuf, runtime::diagnosis::Prepared)>) -> Self {
        let opened = opened.and_then(|(path, store)| {
            let path = LockedIntervalPath::new(path, store.directory_guard()?);
            Ok((path, store))
        });
        let (path, diagnosis) = match opened {
            Ok((path, store)) => (Ok(path), Some(Ok(store))),
            Err(error) => (Err(error), None),
        };
        Self {
            interval: path
                .as_ref()
                .map(LockedIntervalPath::load)
                .unwrap_or_default(),
            diagnosis,
            path,
            open: open_dashboard_at,
            #[cfg(all(test, debug_assertions))]
            probe: None,
        }
    }
}

fn start_monitor(
    cx: &mut App,
    config: Option<IntervalConfig>,
    start: impl FnOnce(SampleInterval) -> io::Result<LiveFeed>,
) -> bool {
    if cx.has_global::<MonitorSession>() {
        return MonitorSession::show_dashboard(cx);
    }
    let interval = config.as_ref().map(|c| c.interval).unwrap_or_default();
    let feed = match start(interval) {
        Ok(feed) => feed,
        Err(error) => {
            #[cfg(debug_assertions)]
            if config.is_none() && cx.has_global::<runtime::ConsentBootstrap>() {
                // No session will take the staged fixture writer.
                drop(cx.remove_global::<runtime::ConsentBootstrap>());
            }
            eprintln!("Mactivity 측정을 시작할 수 없습니다: {error}");
            return false;
        }
    };
    #[cfg(debug_assertions)]
    let fixture = config.is_none();
    let session = MonitorSession::bind(feed, config, cx);
    cx.set_global(session);
    if !MonitorSession::show_dashboard(cx) {
        cx.global_mut::<MonitorSession>().finish();
        return false;
    }
    MonitorSession::restore_menu(cx);
    MonitorSession::start_consent(cx);
    #[cfg(debug_assertions)]
    if fixture {
        bind_fixture_keys(cx, cx.global::<MonitorSession>().binding.session().clone());
    }
    true
}

#[cfg(all(test, debug_assertions))]
fn launch_with_interval_path(
    cx: &mut App,
    mode: Launch,
    start_live: impl FnOnce(SampleInterval) -> io::Result<LiveFeed>,
    interval_path: &std::path::Path,
) -> bool {
    launch(cx, mode, |cx| {
        let Ok(config) = IntervalConfig::for_launch(Ok(interval_path.to_owned())) else {
            return false;
        };
        start_monitor(cx, Some(config), start_live)
    })
}

#[cfg(all(test, debug_assertions))]
use preferences::WriteProbe as IntervalPersistenceProbe;

#[cfg(all(test, debug_assertions))]
fn launch_with_interval_persistence_probe(
    cx: &mut App,
    interval_path: &std::path::Path,
    start_live: impl FnOnce(SampleInterval) -> io::Result<LiveFeed>,
    probe: IntervalPersistenceProbe,
) -> bool {
    launch(cx, Launch::Live, |cx| {
        let Ok(mut config) = IntervalConfig::for_launch(Ok(interval_path.to_owned())) else {
            return false;
        };
        config.probe = Some(probe);
        start_monitor(cx, Some(config), start_live)
    })
}

#[cfg(not(test))]
fn main() -> ExitCode {
    run_application()
}

#[cfg_attr(test, allow(dead_code))]
fn run_application() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mode = match Launch::parse(&args) {
        Some(mode) => mode,
        None => {
            eprintln!("Mactivity: 지원하지 않는 실행 인자입니다.");
            return ExitCode::from(2);
        }
    };
    // Decide ownership before creating the native app, menus or consent listener.
    let config = match mode {
        Launch::Live => match IntervalConfig::load_live(preferences::default_path()) {
            Ok(config) => Some(config),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                eprintln!("Mactivity: 다른 인스턴스가 설정을 사용 중입니다.");
                return ExitCode::SUCCESS;
            }
            Err(error) => {
                eprintln!("Mactivity 설정을 열 수 없습니다: {error}");
                return ExitCode::FAILURE;
            }
        },
        #[cfg(debug_assertions)]
        Launch::Fixture(_) | Launch::KitShell => None,
    };
    let status = Rc::new(Cell::new(ExitCode::SUCCESS));
    let result = status.clone();
    let app = gpui_kit::application()
        .with_quit_mode(match mode {
            Launch::Live => QuitMode::Explicit,
            #[cfg(debug_assertions)]
            Launch::Fixture(fixtures::FixtureKind::Cpu40) => QuitMode::Explicit,
            #[cfg(debug_assertions)]
            Launch::Fixture(_) | Launch::KitShell => QuitMode::LastWindowClosed,
        })
        .with_assets(gpui_kit::assets::AllAssets);
    let consent = match mode {
        Launch::Live => Some(runtime::ConsentBootstrap::before_launch()),
        #[cfg(debug_assertions)]
        Launch::Fixture(fixtures::FixtureKind::Cpu40) => Some(runtime::ConsentBootstrap::fixture(
            runtime::diagnosis::FixtureDirectory::create()
                .and_then(runtime::diagnosis::FixtureDirectory::prepare),
        )),
        #[cfg(debug_assertions)]
        Launch::Fixture(_) | Launch::KitShell => None,
    };
    app.on_reopen(|cx| {
        if cx.has_global::<MonitorSession>() {
            MonitorSession::show_dashboard(cx);
        }
    });
    app.run(move |cx| {
        if let Some(consent) = consent {
            cx.set_global(consent);
        }
        let launched = launch(cx, mode, |cx| start_monitor(cx, config, LiveFeed::start));
        if !launched {
            result.set(ExitCode::FAILURE);
            cx.quit();
        }
        #[cfg(not(debug_assertions))]
        if launched && let Some(updater) = updater::Updater::load() {
            cx.on_action(move |_: &CheckForUpdates, _| updater.check());
            cx.set_menus(menus(true, true));
        }
    });
    status.get()
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::{Launch, bind_fixture_keys, initialize, launch, open_dashboard};
    use crate::{
        dashboard_model::{Resource, TrendKey},
        fixtures::{FixtureKind, FixtureStream},
        live::{LiveFeed, lifecycle_tests::receive},
    };
    use gpui_kit::component::{ActiveTheme, Theme, ThemeMode};
    use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
    use mactivity::{
        metrics::{Observation, Stamp},
        power::Flow,
        sampling::Activity,
    };
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    #[test]
    fn qa_fixture_arguments_accept_only_the_approved_debug_routes() {
        for name in ["kit-shell", "cpu40", "missing-power", "power-transitions"] {
            assert!(
                Launch::parse(&["--qa-fixture".into(), name.into()]).is_some(),
                "{name} must be launchable for independent QA"
            );
        }
        for args in [
            vec!["--qa-fixture".into()],
            vec!["--qa-fixture".into(), "unknown".into()],
            vec!["--qa-fixture".into(), "cpu40".into(), "extra".into()],
            vec!["cpu40".into()],
        ] {
            assert!(Launch::parse(&args).is_none());
        }
    }

    #[gpui_kit::test]
    fn new_dashboard_syncs_to_the_native_window_appearance(cx: &mut TestAppContext) {
        let (window, _) = cx.update(|cx| {
            initialize(cx);
            // A new window must replace a stale theme from a previous window.
            // TestPlatform supplies a Light native window.
            Theme::change(ThemeMode::Dark, None, cx);
            open_dashboard(cx).unwrap()
        });
        cx.update_window(window, |_, window, cx| {
            assert_eq!(window.appearance(), gpui_kit::WindowAppearance::Light);
            assert!(
                !cx.theme().is_dark(),
                "content ignored the native appearance"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn qa_hotkey_drives_one_fixture_worker_through_crossover_partial_and_gap(
        cx: &mut TestAppContext,
    ) {
        let mut feed = LiveFeed::start_fixture(Activity::Foreground, FixtureKind::Cpu40).unwrap();
        let (window, view) = cx.update(|cx| {
            initialize(cx);
            bind_fixture_keys(cx, feed.session().clone());
            open_dashboard(cx).unwrap()
        });
        let first = receive(&mut feed).unwrap().into_sample().unwrap();
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(first, cx)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-2", cx);
            window.click("app-row:/Fixture/Browser.app", cx);
            window.press("cmd-alt-n", cx);
        })
        .unwrap();
        let crossed = receive(&mut feed).unwrap().into_sample().unwrap();
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(crossed, cx)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let browser = window.find("app-row:/Fixture/Browser.app");
            let editor = window.find("app-row:/Fixture/Editor.app");
            assert!(browser.label().unwrap().contains("6%"));
            assert!(editor.label().unwrap().contains("32%"));
            assert!(browser.bounds().top() < editor.bounds().top());
            assert_eq!(window.find("process-inspector").focused(), Some(true));
            window.press("cmd-alt-n", cx);
        })
        .unwrap();
        let partial = receive(&mut feed).unwrap().into_sample().unwrap();
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(partial, cx)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .find("app-row:/Fixture/Browser.app")
                    .label()
                    .unwrap()
                    .contains("20%")
            );
            window.press("cmd-alt-n", cx);
        })
        .unwrap();
        let gap = receive(&mut feed).unwrap().into_sample().unwrap();
        assert!(matches!(
            gap.as_ref().as_ref().unwrap().ring(Resource::Cpu).value(),
            Observation::Missing(_)
        ));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(gap, cx)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-alt-n", cx);
        })
        .unwrap();
        let resumed = receive(&mut feed).unwrap().into_sample().unwrap();
        let timeline = resumed
            .as_ref()
            .as_ref()
            .unwrap()
            .timeline(&TrendKey::Resource(Resource::Cpu));
        assert!(!timeline.points().last().unwrap().connects());
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(resumed, cx)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("process-inspector").label(), Some("Browser"));
            window.press("escape", cx);
            assert_eq!(
                window.find("app-row:/Fixture/Browser.app").focused(),
                Some(true)
            );
        })
        .unwrap();
        feed.session().shutdown().unwrap();
    }

    #[test]
    fn power_fixture_changes_direction_automatically_on_successive_worker_frames() {
        let mut feed =
            LiveFeed::start_fixture(Activity::Foreground, FixtureKind::PowerTransitions).unwrap();
        for expected in [
            Flow::AdapterToMacAndBattery,
            Flow::BatteryToMac,
            Flow::AdapterToMac,
            Flow::AdapterAndBatteryToMac,
        ] {
            let update = receive(&mut feed).unwrap().into_sample().unwrap();
            assert_eq!(
                update.as_ref().as_ref().unwrap().power().unwrap().flow(),
                expected
            );
        }
        feed.session().shutdown().unwrap();
    }

    #[gpui_kit::test]
    fn keyboard_selection_updates_inspector_and_escape_restores_list(cx: &mut TestAppContext) {
        let windows = cx.update(|cx| {
            assert!(launch(cx, Launch::KitShell, |_| panic!(
                "unexpected sampler"
            )));
            cx.windows()
        });
        assert_eq!(windows.len(), 1, "fixture must open one Kit window");
        cx.update_window(windows[0], |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("inspector").label(), Some("노트"));
            window.press("down", cx);
            assert_eq!(window.find("inspector").label(), Some("캔버스"));
            window.press("enter", cx);
        })
        .unwrap();
        // Kit delivers ListEvent::Confirm after the input dispatch returns.
        cx.update_window(windows[0], |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("inspector").focused(), Some(true));
            window.press("escape", cx);
            assert_eq!(window.find("inspector").focused(), Some(false));
            window.press("up", cx);
            assert_eq!(window.find("inspector").label(), Some("노트"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn ordinary_launch_waits_without_inspectable_apps(cx: &mut TestAppContext) {
        let mode = Launch::parse(&[]).unwrap();
        assert!(matches!(mode, Launch::Live));
        let sandbox = IntervalSandbox::new();
        let (feed, publish) = LiveFeed::manual();
        let windows = cx.update(|cx| {
            assert!(super::launch_with_interval_path(
                cx,
                mode,
                |_| Ok(feed),
                &sandbox.path(),
            ));
            cx.windows()
        });
        assert_eq!(windows.len(), 1, "ordinary launch must open one Kit window");
        cx.update_window(windows[0], |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window
                    .try_find("view-title")
                    .and_then(|title| title.label().map(str::to_owned)),
                Some("대시보드".into()),
                "ordinary launch must show Dashboard before the first sample"
            );
            assert!(window.find("sample-status").visible());
            for card in ["overview-CPU", "overview-GPU", "overview-RAM"] {
                assert!(window.find(card).visible());
            }
            for id in ["cpu-ring", "gpu-ring", "ram-ring"] {
                assert!(window.find(id).label().unwrap().contains("—"));
            }
            assert!(window.try_find("inspector").is_none());
            assert!(window.try_find("process-inspector").is_none());
        })
        .unwrap();

        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        let start = Instant::now();
        for (second, cpu, ram, history) in
            [(0, "40%", "50%", "측정 1회"), (1, "42%", "51%", "측정 2회")]
        {
            let stamp = Stamp {
                at: start + Duration::from_secs(second),
                epoch: 0,
            };
            publish(stamp, Arc::new(stream.sample(stamp)));
            cx.run_until_parked();
            cx.update_window(windows[0], |_, window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("sample-status").is_none());
                assert!(window.find("cpu-ring").label().unwrap().contains(cpu));
                assert!(window.find("ram-ring").label().unwrap().contains(ram));
                for card in ["overview-CPU", "overview-RAM"] {
                    let trace = window.within(card).find("trace");
                    assert!(trace.label().unwrap().contains(history), "{card}");
                }
            })
            .unwrap();
        }
    }

    pub(crate) struct IntervalSandbox(std::path::PathBuf);

    impl IntervalSandbox {
        pub(crate) fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            loop {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let directory = std::env::temp_dir()
                    .join(format!("mactivity-interval-{}-{id}", std::process::id()));
                match std::fs::create_dir(&directory) {
                    Ok(()) => return Self(directory),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("create isolated interval directory: {error}"),
                }
            }
        }

        pub(crate) fn path(&self) -> std::path::PathBuf {
            self.0.join("interval-ms")
        }
    }

    impl Drop for IntervalSandbox {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_dir_all(&self.0) {
                eprintln!("remove isolated interval directory: {error}");
            }
        }
    }

    #[test]
    fn initial_interval_read_rejects_directory_replacement_after_lock() {
        use std::fs;

        let sandbox = IntervalSandbox::new();
        let directory = sandbox.0.join("preferences");
        let path = directory.join("interval-ms");
        fs::create_dir(&directory).unwrap();
        fs::write(&path, b"2000").unwrap();
        let owner = crate::runtime::diagnosis::Prepared::open(&directory).unwrap();

        fs::rename(&directory, sandbox.0.join("original")).unwrap();
        fs::create_dir(&directory).unwrap();
        fs::write(&path, b"500").unwrap();
        let replacement = super::IntervalConfig::for_launch(Ok(path.clone())).unwrap();
        assert_eq!(replacement.interval.as_millis(), 500);

        let config = super::IntervalConfig::load_opened(Ok((path, owner)));
        assert_eq!(
            config.interval,
            mactivity::sampling::SampleInterval::default(),
            "the initial interval must fall back instead of reading the replacement"
        );
    }

    fn open_with_interval_path(
        cx: &mut TestAppContext,
        path: &std::path::Path,
    ) -> (
        gpui_kit::AnyWindowHandle,
        impl Fn(Stamp, crate::live::SharedSample) + use<>,
    ) {
        let (feed, publish) = LiveFeed::manual();
        let window = cx.update(|cx| {
            assert!(super::launch_with_interval_path(
                cx,
                Launch::parse(&[]).unwrap(),
                |_| Ok(feed),
                path,
            ));
            let windows = cx.windows();
            assert_eq!(windows.len(), 1, "one ordinary Dashboard window");
            windows[0]
        });
        (window, publish)
    }

    fn assert_interval(window: &gpui_kit::Window, milliseconds: u32) {
        let expected = match milliseconds {
            100 => "0.1초",
            300 => "0.3초",
            500 => "0.5초",
            1000 => "1초",
            2000 => "2초",
            5000 => "5초",
            10000 => "10초",
            _ => panic!("unexpected test interval: {milliseconds}"),
        };
        let header = window.find("sampling-interval");
        assert_eq!(header.value(), Some(expected));
    }

    fn close_interval_window(cx: &mut TestAppContext, handle: gpui_kit::AnyWindowHandle) {
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.windows().is_empty()));
    }

    #[gpui_kit::test]
    fn cadence_selection_survives_tab_activation_and_visibility_changes(cx: &mut TestAppContext) {
        let sandbox = IntervalSandbox::new();
        let (handle, _) = open_with_interval_path(cx, &sandbox.path());
        let other = cx.add_window(crate::dashboard::DashboardView::new);
        cx.update_window(handle, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_interval(window, 1000);
        })
        .unwrap();
        for milliseconds in [100, 300, 500, 1000, 2000, 5000, 10000] {
            let choice = format!("interval-{milliseconds}");
            cx.update_window(handle, |_, window, cx| {
                window.press("cmd-,", cx);
                assert!(window.find("interval-settings").visible());
                assert_eq!(window.find("view-title").label(), Some("설정"));
                window.click(choice.clone(), cx);
                assert_eq!(window.find(choice.clone()).selected(), Some(true));
                window.click(choice, cx);
                window.press("escape", cx);
                assert!(window.try_find("interval-settings").is_none());
                window.press("cmd-3", cx);
                assert_eq!(window.find("view-title").label(), Some("GPU"));
                assert_interval(window, milliseconds);
            })
            .unwrap();
            cx.update_window(other.into(), |_, window, _| window.activate_window())
                .unwrap();
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                assert!(!window.is_window_active());
                assert_interval(window, milliseconds);
            })
            .unwrap();
            cx.simulate_window_visibility_change(handle, gpui_kit::WindowVisibility::Hidden);
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                assert_interval(window, milliseconds);
            })
            .unwrap();
            cx.simulate_window_visibility_change(handle, gpui_kit::WindowVisibility::Visible);
            cx.update_window(handle, |_, window, _| window.activate_window())
                .unwrap();
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.press("cmd-1", cx);
                assert_eq!(window.find("view-title").label(), Some("대시보드"));
                assert_interval(window, milliseconds);
            })
            .unwrap();
        }
        cx.update_window(other.into(), |_, window, _| window.remove_window())
            .unwrap();
        close_interval_window(cx, handle);
    }

    #[gpui_kit::test]
    fn interval_pref_shortcut_applies_and_restores_last_selection(cx: &mut TestAppContext) {
        let sandbox = IntervalSandbox::new();
        let path = sandbox.path();
        let (first, publish) = open_with_interval_path(cx, &path);
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        let stamp = Stamp {
            at: Instant::now(),
            epoch: 0,
        };
        publish(stamp, Arc::new(fixture.sample(stamp)));
        cx.run_until_parked();
        cx.update_window(first, |_, window, cx| {
            window.render_frame(cx);
            assert_interval(window, 1000);
            assert!(window.find("cpu-ring").label().unwrap().contains("40%"));
            window.press("cmd-,", cx);
            window.click("advanced-sensors", cx);
            assert_eq!(window.find("advanced-sensors").checked(), Some(true));
            window.press("escape", cx);
            window.press("cmd-2", cx);
            window.press("cmd-f", cx);
            assert_eq!(window.find("app-search").focused(), Some(true));
            window.press("cmd-,", cx);
            window.click("interval-300", cx);
            assert_interval(window, 300);
            window.press("escape", cx);
            assert!(window.try_find("interval-settings").is_none());
            assert_eq!(window.find("view-title").label(), Some("CPU"));
            assert_eq!(window.find("app-search").focused(), Some(true));
        })
        .unwrap();
        close_interval_window(cx, first);
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "300");
        assert_eq!(std::fs::read_dir(&sandbox.0).unwrap().count(), 1);

        let mut restarted = cx.new_app();
        let (second, _) = open_with_interval_path(&mut restarted, &path);
        restarted
            .update_window(second, |_, window, cx| {
                window.render_frame(cx);
                assert_interval(window, 300);
                assert!(window.find("sample-status").visible());
                assert!(window.find("cpu-ring").label().unwrap().contains("—"));
                window.press("cmd-,", cx);
                assert_eq!(window.find("advanced-sensors").checked(), Some(false));
                for _ in 0..8 {
                    if window.find("interval-1000").focused() == Some(true) {
                        break;
                    }
                    window.press("tab", cx);
                }
                assert_eq!(window.find("interval-1000").focused(), Some(true));
                window.press("enter", cx);
                window.press("escape", cx);
                assert_interval(window, 1000);
            })
            .unwrap();
        close_interval_window(&mut restarted, second);
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "1000");
    }

    #[gpui_kit::test]
    fn interval_pref_invalid_file_falls_back_to_one_second(cx: &mut TestAppContext) {
        for contents in [b"".as_slice(), b"99", b"301", b"-100", b"\xff300"] {
            let sandbox = IntervalSandbox::new();
            let path = sandbox.path();
            std::fs::write(&path, contents).unwrap();
            let mut app = cx.new_app();
            let (handle, _) = open_with_interval_path(&mut app, &path);
            app.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                assert_interval(window, 1000);
            })
            .unwrap();
            close_interval_window(&mut app, handle);
        }
    }

    #[gpui_kit::test]
    async fn interval_pref_failed_write_keeps_live_selection_and_reports_error(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::test::TestAppContextExt;

        let sandbox = IntervalSandbox::new();
        let path = sandbox.path();
        std::fs::create_dir(&path).unwrap();
        let (handle, _) = open_with_interval_path(cx, &path);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_interval(window, 1000);
            window.press("cmd-,", cx);
            window.click("interval-300", cx);
            assert_interval(window, 300);
        })
        .unwrap();
        cx.wait_for(handle, Duration::from_secs(1), |window, _| {
            window
                .try_find("interval-save-error")
                .is_some_and(|error| error.visible())
        })
        .await;
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_interval(window, 300);
        })
        .unwrap();
        close_interval_window(cx, handle);
        assert!(path.is_dir());
    }

    #[gpui_kit::test]
    fn interval_pref_rapid_changes_persist_only_the_final_value(cx: &mut TestAppContext) {
        use std::sync::mpsc::{self, TryRecvError};

        let sandbox = IntervalSandbox::new();
        let path = sandbox.path();
        let (release, writer_gate) = mpsc::channel();
        let (write_attempts, observed) = mpsc::channel();
        let handle = cx.update(|cx| {
            let (feed, _) = LiveFeed::manual();
            assert!(super::launch_with_interval_persistence_probe(
                cx,
                &path,
                |_| Ok(feed),
                super::IntervalPersistenceProbe {
                    writer_gate,
                    write_attempts,
                },
            ));
            let windows = cx.windows();
            assert_eq!(windows.len(), 1, "one ordinary Dashboard window");
            windows[0]
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-,", cx);
            for choice in ["interval-100", "interval-10000", "interval-300"] {
                window.click(choice, cx);
            }
            assert_interval(window, 300);
        })
        .unwrap();
        assert!(matches!(observed.try_recv(), Err(TryRecvError::Empty)));
        release.send(()).unwrap();
        close_interval_window(cx, handle);
        let attempts: Vec<_> = observed.try_iter().collect();
        assert_eq!(attempts, [300], "actual preference write attempts");
        assert!(matches!(
            observed.try_recv(),
            Err(TryRecvError::Disconnected)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "300");
        assert_eq!(std::fs::read_dir(&sandbox.0).unwrap().count(), 1);
    }
}
