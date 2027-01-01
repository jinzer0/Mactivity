use super::visual::{Metrics, hint};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::*;
use mactivity::power::Flow;
use std::time::Duration;

const FLOW_HEIGHT: Rems = Rems(4.5);
const TRACK_STROKE: Pixels = px(2.);
const ARROW_LENGTH: Pixels = px(5.);
const LIGHT_SPEED: f32 = 145.;
const MARKER_SIZE: Pixels = px(12.);
const MARKER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12">
  <circle cx="6" cy="6" r="2.3" fill="white"/>
  <circle cx="6" cy="6" r="4.3" fill="none" stroke="white" stroke-opacity=".42"/>
</svg>"#;

const ADAPTER: Point<f32> = point(1. / 6., 0.5);
const MAC: Point<f32> = point(0.5, 0.5);
const BATTERY: Point<f32> = point(5. / 6., 0.5);
const ROUTE_DROP: f32 = 0.94;

const INLET: &[Point<f32>] = &[ADAPTER, MAC];
const DISCHARGE: &[Point<f32>] = &[BATTERY, MAC];
const CHARGE: &[Point<f32>] = &[
    ADAPTER,
    point(ADAPTER.x, ROUTE_DROP),
    point(BATTERY.x, ROUTE_DROP),
    BATTERY,
];

fn route_color(m: Metrics, route: &[Point<f32>]) -> Hsla {
    if route == INLET { m.accent } else { m.power }
}

fn paths(flow: Flow) -> &'static [&'static [Point<f32>]] {
    match flow {
        Flow::Unknown => &[],
        Flow::BatteryToMac => &[DISCHARGE],
        Flow::AdapterToMac | Flow::UpsToMac => &[INLET],
        Flow::AdapterToMacAndBattery => &[INLET, CHARGE],
        Flow::AdapterAndBatteryToMac => &[INLET, DISCHARGE],
    }
}

pub(super) fn diagram(m: Metrics, flow: Flow, animate: bool) -> Div {
    let routes = paths(flow);
    let nodes = [
        (
            ADAPTER,
            if flow == Flow::UpsToMac {
                IconName::Zap
            } else {
                IconName::Plug
            },
            if flow == Flow::UpsToMac {
                "UPS"
            } else {
                "어댑터"
            },
            m.accent,
        ),
        (MAC, IconName::Laptop, "Mac", m.accent),
        (BATTERY, IconName::Battery, "배터리", m.power),
    ];
    v_flex()
        .min_w_0()
        .pb_2()
        .child(
            v_flex()
                .relative()
                .h(if m.compact { rems(3.375) } else { FLOW_HEIGHT })
                .justify_center()
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            for route in routes {
                                paint_track(window, bounds, route, route_color(m, route));
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .children((animate && !routes.is_empty()).then(|| {
                    // GPUI moves the markers in the retained scene between telemetry updates.
                    container_query(move |size, window, _| {
                        let mut layer = div().size_full();
                        if window.is_visible() {
                            layer = layer.children(routes.iter().filter_map(|route| {
                                light_lane(route, size, route_color(m, route))
                            }));
                        }
                        layer
                    })
                    .absolute()
                }))
                .child(h_flex().children(nodes.iter().map(|(at, icon, _, color)| {
                    let active = routes
                        .iter()
                        .any(|route| route.first() == Some(at) || route.last() == Some(at));
                    h_flex().flex_1().min_w_0().justify_center().child(
                        h_flex()
                            .size(if m.compact { rems(2.125) } else { rems(2.75) })
                            .justify_center()
                            .rounded_lg()
                            .bg(m.background)
                            .child(
                                Icon::new(*icon)
                                    .size(if m.compact { rems(1.125) } else { rems(1.5) })
                                    .text_color(if active { *color } else { m.muted }),
                            ),
                    )
                }))),
        )
        .child(h_flex().children(nodes.map(|(_, _, label, _)| {
            h_flex()
                .flex_1()
                .min_w_0()
                .justify_center()
                .child(hint(m, label))
        })))
}

fn paint_track(window: &mut Window, bounds: Bounds<Pixels>, route: &[Point<f32>], color: Hsla) {
    let at =
        |p: Point<f32>| bounds.origin + point(bounds.size.width * p.x, bounds.size.height * p.y);
    let mut path = PathBuilder::stroke(TRACK_STROKE);
    path.move_to(at(route[0]));
    for &vertex in &route[1..] {
        path.line_to(at(vertex));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color.opacity(0.48));
    }
    if let Some((from, to)) = light_segment(route) {
        let mut path = PathBuilder::stroke(TRACK_STROKE);
        let middle = at(point((from.x + to.x) / 2., from.y));
        let back = ARROW_LENGTH * (from.x - to.x).signum();
        path.move_to(middle + point(back, -ARROW_LENGTH));
        path.line_to(middle);
        path.line_to(middle + point(back, ARROW_LENGTH));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

fn light_segment(route: &[Point<f32>]) -> Option<(Point<f32>, Point<f32>)> {
    route.windows(2).find_map(|pair| {
        ((pair[1].x - pair[0].x).abs() > f32::EPSILON).then_some((pair[0], pair[1]))
    })
}

fn light_lane(route: &[Point<f32>], size: Size<Pixels>, color: Hsla) -> Option<Div> {
    let (from, to) = light_segment(route)?;
    let distance = size.width * (to.x - from.x);
    let width = distance.abs();
    if width <= MARKER_SIZE {
        return None;
    }
    let start = if distance > px(0.) { px(0.) } else { width };
    let motion = TimedTransformation::new(Duration::from_secs_f32(f32::from(width) / LIGHT_SPEED))
        .to(Transformation::translate(point(distance, px(0.))))
        .with_max_fps(30.);
    Some(
        div()
            .absolute()
            .left(size.width * from.x.min(to.x))
            .top(size.height * from.y - MARKER_SIZE / 2.)
            .w(width)
            .h(MARKER_SIZE)
            .overflow_hidden()
            .child(
                svg()
                    .data(MARKER)
                    .absolute()
                    .left(start - MARKER_SIZE / 2.)
                    .top(px(0.))
                    .w(MARKER_SIZE)
                    .h(MARKER_SIZE)
                    .text_color(color)
                    .with_timed_transformation(motion),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::{light_segment, paths};
    use mactivity::power::Flow;

    #[test]
    fn light_follows_each_supply_route_toward_its_destination() {
        let cases: &[(Flow, &[(f32, f32)])] = &[
            (Flow::AdapterToMac, &[(100., 300.)]),
            (Flow::UpsToMac, &[(100., 300.)]),
            (Flow::BatteryToMac, &[(500., 300.)]),
            (Flow::AdapterToMacAndBattery, &[(100., 300.), (100., 500.)]),
            (Flow::AdapterAndBatteryToMac, &[(100., 300.), (500., 300.)]),
            (Flow::Unknown, &[]),
        ];
        for &(flow, expected) in cases {
            let routes = paths(flow);
            assert_eq!(routes.len(), expected.len(), "{flow:?}");
            for (&route, &(source, destination)) in routes.iter().zip(expected) {
                let (from, to) = light_segment(route).unwrap();
                assert!((from.x * 600. - source).abs() < 0.01);
                assert!((to.x * 600. - destination).abs() < 0.01);
                let y = if destination == 500. { 0.94 } else { 0.5 };
                assert!((from.y - y).abs() < 0.001 && (to.y - y).abs() < 0.001);
            }
        }
    }
}
