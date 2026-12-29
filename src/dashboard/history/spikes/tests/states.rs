use super::*;

#[gpui_kit::test]
fn empty_high_usage_history_distinguishes_recording_off_from_no_events(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let (changed, saved) = mpsc::channel();
    let store = DiagnosisStore::start(
        sandbox.path().parent().unwrap(),
        || SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000),
        move || changed.send(()).unwrap(),
    )
    .unwrap();
    let (feed, _) = LiveFeed::manual();
    let session = feed.session().clone();
    session.attach_store(store).unwrap();
    let (window, _) = cx.update(|cx| {
        crate::initialize(cx);
        gpui_kit::open_window(crate::window_options(false, cx), cx, |win, cx| {
            cx.new(|cx| DashboardView::new(win, cx).with_history(Some(session.clone())))
        })
        .unwrap()
    });
    cx.update_window(window, |_, win, cx| {
        win.press("cmd-2", cx);
        assert_eq!(
            win.find("spike-summaries").label(),
            Some("높은 사용량 기록")
        );
        win.click("spike-summaries", cx);
        let status = win.find("spike-summary-status");
        assert!(status.visible());
        assert!(
            status
                .label()
                .is_some_and(|text| text.contains("꺼져") && text.contains("설정"))
        );
        assert!(win.find_all("spike-reading").is_empty());
    })
    .unwrap();

    session
        .set_diagnosis_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..Default::default()
        })
        .unwrap();
    saved.recv_timeout(Duration::from_secs(3)).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        let status = win.find("spike-summary-status");
        assert!(status.visible());
        assert!(status.label().is_some_and(|text| {
            text.contains("24시간") && text.contains("없습니다") && text.contains("30초")
        }));
        assert!(win.find_all("spike-reading").is_empty());
    })
    .unwrap();
    session.finish_store().unwrap();
}
