use super::Metrics;
use crate::{
    dashboard::tests::open,
    dashboard_model::{DashboardStream, ProducerFrame, Resource},
};
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};
use mactivity::{
    metrics::{Missing, Observation, Stamp},
    system::{NativeSample, TransferScope, select_volumes},
};
use std::{sync::Arc, time::Duration};

#[gpui_kit::test]
fn paired_transfer_scale_draws_half_height_zero_and_missing_distinctly(cx: &mut TestAppContext) {
    use Observation::{Measured, Missing as Gap};
    let (handle, view, mut fixture, at) = open(cx);
    cx.simulate_window_resize(handle, size(px(1100.), px(1100.)));
    let mut stream = DashboardStream::default();
    for second in 0..3 {
        let stamp = Stamp {
            at: at + Duration::from_secs(second),
            epoch: 1,
        };
        let fixture = fixture.sample(stamp).unwrap();
        let Measured(base) = fixture.system() else {
            panic!("expected native transfer fixtures");
        };
        let mut transfers = base.transfers.clone();
        for pair in &mut transfers {
            let peak = match pair.incoming.scope {
                TransferScope::PhysicalDevice(_) => 2_000_000.,
                TransferScope::Interface(_) => 4_000_000.,
            };
            pair.incoming.value = match second {
                0 => Measured(peak),
                2 => Measured(0.),
                _ => Gap(Missing::PermissionDenied),
            };
            pair.outgoing.value = if second == 0 {
                Measured(peak / 2.)
            } else {
                Gap(Missing::PermissionDenied)
            };
        }
        let native = NativeSample {
            system: base.system.clone(),
            volumes: select_volumes(&base.volumes.detail),
            network: base.network.clone(),
            transfers,
            started: stamp,
            finished: stamp,
            sensor_attempts: Vec::new(),
            queries: Vec::new(),
        };
        let sample = stream
            .present(ProducerFrame::new(stamp).with_system(Measured(native)))
            .unwrap();
        cx.update(|cx| {
            view.update(cx, |view, cx| {
                view.update_snapshot(Arc::new(Ok(sample)), cx)
            })
        });
    }
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for (shortcut, pair, peak) in [
            ("cmd-7", "transfer-디스크 7", 2.),
            ("cmd-6", "transfer-fixture-en0", 4.),
        ] {
            window.press(shortcut, cx);
            let traces = window.within(pair).find_all("trace");
            assert_eq!(traces.len(), 2);
            let [incoming, outgoing] = [2, 1].map(|count| {
                let range = format!("최근 60초 · 측정 {count}회 · 0.00–{peak:.2} MB/s");
                traces
                    .iter()
                    .find(|trace| trace.label() == Some(range.as_str()))
                    .unwrap_or_else(|| panic!("{pair}: expected {range}"))
            });
            let m = Metrics::new(window, cx);
            let [read_color, write_color] = if shortcut == "cmd-7" {
                [m.storage; 2]
            } else {
                [m.network, m.trace(Resource::Gpu)]
            };
            let dots = |trace: &gpui_kit::test::ElementSnapshot, accent: gpui_kit::Hsla| {
                let scale = window.scale_factor();
                let bounds = trace.bounds().scale(scale);
                let mut points: Vec<_> = window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| {
                        let diameter = quad.bounds.size.width;
                        [px(3.).scale(scale), px(5.).scale(scale)].contains(&diameter)
                            && quad.bounds.size.height == diameter
                            && quad.background.as_solid().is_some_and(|color| {
                                color.a > 0. && color.alpha(1.) == accent.alpha(1.)
                            })
                            && bounds.contains(&quad.bounds.center())
                    })
                    .map(|quad| quad.bounds.center())
                    .collect();
                points.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap());
                // GPUI may split one rounded marker into quads with distinct clip masks.
                points.dedup();
                points
            };
            let read = dots(incoming, read_color);
            let write = dots(outgoing, write_color);
            assert_eq!(read.len(), 2, "{pair}: peak and zero must be isolated");
            assert_eq!(write.len(), 1, "{pair}: missing must not paint a zero");
            let local_y = |trace: &gpui_kit::test::ElementSnapshot, y| {
                y - trace.bounds().scale(window.scale_factor()).top()
            };
            let peak_y = local_y(incoming, read[0].y);
            let zero_y = local_y(incoming, read[1].y);
            let half_y = local_y(outgoing, write[0].y);
            let middle = (zero_y + peak_y) / 2.;
            let tolerance = (zero_y - peak_y) / 40.;
            assert!(zero_y > peak_y && (middle - tolerance..=middle + tolerance).contains(&half_y));
        }
    })
    .unwrap();
}
