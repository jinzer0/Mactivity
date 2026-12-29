use super::{
    DashboardView, core_motion::fraction, metric_motion::MetricMotion, resource_index,
    resource_tab, tab_name,
};
use crate::dashboard_model::{
    ActivityPresentation, DashboardSample, Resource, RingBand, RingPresentation, Timeline,
    TrendKey, current_value, missing_text,
};
use gpui_kit::component::{ActiveTheme, Colorize, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    metrics::{Missing, Observation, Stamp},
    system::{NativeSample, TransferSample, TransferScope, decimal_megabytes_per_second},
};
use std::f32::consts::TAU;

mod measurement;
use measurement::transfer_axis_range;
#[cfg(all(test, debug_assertions))]
#[path = "transfer_qa_tests.rs"]
mod transfer_qa_tests;
pub(super) use measurement::{
    measurement_text, memory_capacity, memory_size, memory_size as megabytes, observed, percent,
    resource_percent,
};

pub(super) const RAIL_WIDTH: Rems = Rems(10.);
pub(super) const COLLECTION_HEIGHT: Rems = Rems(20.);
const TRANSFER_TRACE_HEIGHT: Rems = Rems(3.);
const STACK_WIDTH: f32 = 54.;
const INSPECTOR_STACK_WIDTH: f32 = 43.;
const RING_DIAMETER: Rems = Rems(7.);
const RING_STROKE: Pixels = px(5.);
const TRACE_STROKE: Pixels = px(1.5);
const TRACE_DOT: Pixels = px(3.);
const ARC_RESOLUTION: f32 = 96.;

#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub compact: bool,
    pub super_core: Hsla,
    pub background: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub rail: Hsla,
    pub rail_text: Hsla,
    pub surface: Hsla,
    pub border: Hsla,
    pub track: Hsla,
    pub grid: Hsla,
    pub focus: Hsla,
    pub radius: Pixels,
    pub normal: Hsla,
    pub caution: Hsla,
    pub high: Hsla,
    pub(super) consumption_trace: Hsla,
    pub(super) power_recovery: Option<f32>,
    traces: [Hsla; 3],
    rings: [MetricMotion; 3],
    hide_trace: bool,
}

impl Metrics {
    pub fn new(window: &Window, cx: &App) -> Self {
        let t = cx.theme();
        let dark = t.is_dark();
        let accent = t.chart_bullish.mix_oklab(t.cyan, 0.78);
        let paper = t
            .background
            .mix_oklab(t.blue, if dark { 0.90 } else { 0.99 });
        Self {
            compact: window.viewport_size().height < window.rem_size() * 51.,
            super_core: t.blue.mix_oklab(t.magenta, 0.56),
            background: paper,
            text: t.foreground,
            muted: t.muted_foreground,
            rail: t.sidebar.mix_oklab(accent, if dark { 0.88 } else { 0.95 }),
            rail_text: t.sidebar_foreground,
            surface: t.muted.mix_oklab(accent, 0.94),
            border: t
                .border
                .mix_oklab(t.foreground, if dark { 0.90 } else { 0.95 }),
            track: t.muted,
            grid: t.chart_grid,
            focus: t.ring,
            radius: t.radius,
            normal: t.green.mix_oklab(accent, 0.58),
            caution: if dark {
                t.yellow
            } else {
                t.yellow.darken(0.28)
            },
            high: t.red,
            consumption_trace: t.chart_bearish,
            power_recovery: None,
            traces: [accent, t.blue, t.muted_foreground],
            rings: [MetricMotion::default(); 3],
            hide_trace: false,
        }
    }

    pub(super) fn without_trace(mut self, hidden: bool) -> Self {
        self.hide_trace = hidden;
        self
    }

    pub(super) fn with_motion(mut self, window: &Window, cx: &App, view: &DashboardView) -> Self {
        if window.is_visible() {
            let now = cx.background_executor().now();
            self.power_recovery = view.power_recovery(now, cx);
            self.rings = Resource::ALL.map(|r| view.ring_motion(r, now, cx));
        }
        self
    }

    pub(super) fn ring_motion(
        self,
        resource: Resource,
        reading: Option<&RingPresentation>,
    ) -> MetricMotion {
        let Some(reading) = reading.filter(|r| r.band() != RingBand::Unavailable) else {
            return MetricMotion::default();
        };
        let mut motion = self.rings[resource_index(resource)];
        motion.arc = motion.arc.or_else(|| scalar(reading.value()).map(fraction));
        motion
    }

    pub fn stacked(self, window: &Window) -> bool {
        window.viewport_size().width < window.rem_size() * STACK_WIDTH
    }

    pub fn inspector_stacked(self, window: &Window) -> bool {
        window.viewport_size().width < window.rem_size() * INSPECTOR_STACK_WIDTH
    }

    pub fn trace(self, r: Resource) -> Hsla {
        match r {
            Resource::Cpu => self.traces[0],
            Resource::Gpu => self.traces[1],
            Resource::Ram => self.traces[2],
        }
    }

    pub fn band(self, b: RingBand) -> Hsla {
        match b {
            RingBand::Normal => self.normal,
            RingBand::Caution => self.caution,
            RingBand::High => self.high,
            RingBand::Unavailable => self.border,
        }
    }
}

pub(super) fn title(text: &'static str) -> impl IntoElement {
    div()
        .id("view-title")
        .role(Role::Heading)
        .aria_label(text)
        .test_support()
        .text_3xl()
        .line_height(relative(1.1))
        .font_weight(FontWeight::BOLD)
        .child(text)
}

pub(super) fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub(super) fn hint(m: Metrics, text: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .line_height(relative(1.2))
        .text_color(m.muted)
        .child(text.into())
}

pub(super) fn number(text: impl Into<SharedString>) -> Div {
    div()
        .font_family("Menlo")
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub(super) fn section(m: Metrics, text: &'static str) -> Div {
    v_flex()
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(m.border)
        .child(heading(text))
}

pub(super) fn fact(
    m: Metrics,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> Div {
    fact_with_value(m, label, number(value).text_sm())
}

pub(super) fn fact_with_value(
    m: Metrics,
    label: impl Into<SharedString>,
    value: impl IntoElement,
) -> Div {
    h_flex()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .gap_x_3()
        .gap_y_1()
        .py_1()
        .border_b_1()
        .border_color(m.border)
        .child(div().text_sm().child(label.into()))
        .child(value)
}

pub(super) fn compact_fact(
    m: Metrics,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> Div {
    h_flex()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .gap_x_1()
        .child(hint(m, label))
        .child(number(value).text_xs().line_height(relative(1.2)))
}

pub(super) fn scalar(value: Observation<f64>) -> Option<f64> {
    match value {
        Observation::Measured(v) | Observation::Partial { subtotal: v, .. } if v.is_finite() => {
            Some(v)
        }
        _ => None,
    }
}

pub(super) fn with_reason<T>(value: Observation<T>, text: String) -> String {
    match value {
        Observation::Measured(_) => text,
        Observation::Partial { reason, .. } => {
            format!("{text} · 일부 측정: {}", missing_text(reason))
        }
        Observation::Missing(reason) => format!("— · {}", missing_text(reason)),
    }
}

pub(super) fn quantity(value: Observation<f64>, digits: usize, unit: &str) -> String {
    let text = scalar(value).map_or_else(|| "—".into(), |v| format!("{v:.digits$}{unit}"));
    with_reason(value, text)
}

pub(super) fn missing(reason: Missing) -> String {
    format!("— · {}", missing_text(reason))
}

pub(super) fn system(sample: Option<&DashboardSample>) -> Observation<&NativeSample> {
    sample.map_or(
        Observation::Missing(Missing::Pending),
        DashboardSample::system,
    )
}

pub(super) fn transfer_rate(bytes: Observation<f64>) -> String {
    quantity(decimal_megabytes_per_second(bytes), 2, " MB/s")
}

pub(super) fn logical_io<S>(m: Metrics, activity: &ActivityPresentation<S>, stamp: Stamp) -> Div {
    let usage = activity.usage();
    h_flex().gap_x_3().gap_y_1().flex_wrap().children(
        [("읽기", &usage.read), ("쓰기", &usage.written)].map(|(label, reading)| {
            hint(
                m,
                format!("{label} {}", transfer_rate(current_value(reading, stamp))),
            )
        }),
    )
}

pub(super) fn transfer(
    m: Metrics,
    scope: TransferScope,
    title: Option<String>,
    data: Option<&TransferSample>,
    sample: Option<&DashboardSample>,
) -> impl IntoElement {
    let (name, rows) = match &scope {
        TransferScope::Interface(id) => (
            id.clone(),
            [
                ("수신", "다운로드", "network-receive".into()),
                ("송신", "업로드", "network-send".into()),
            ],
        ),
        TransferScope::PhysicalDevice(id) => (
            format!("디스크 {id}"),
            [
                ("읽기", "읽기", format!("physical-read-{id}")),
                ("쓰기", "쓰기", format!("physical-write-{id}")),
            ],
        ),
    };
    let keys = [TrendKey::Incoming(scope.clone()), TrendKey::Outgoing(scope)];
    let timelines = keys.map(|key| sample.map(|s| s.timeline(&key)));
    // The native transfer producer publishes both byte rates for this same device/interface.
    let pair_extent = timelines
        .iter()
        .flatten()
        .flat_map(|timeline| timeline.points())
        .filter_map(|p| scalar(p.value()))
        .map(|bytes| (bytes * 1e-6) as f32)
        .reduce(f32::max)
        .map(|peak| (0., peak.max(0.)));
    v_flex()
        .id(format!("transfer-{name}"))
        .gap_2()
        .py_2()
        .border_b_1()
        .border_color(m.border)
        .children(title.map(heading))
        .children(rows.into_iter().zip(timelines).enumerate().map(
            |(i, ((row_id, label, id), timeline))| {
                let rate = data.map(|t| if i == 0 { &t.incoming } else { &t.outgoing });
                let current = transfer_rate(match (rate, sample) {
                    (Some(reading), Some(s)) => current_value(reading, s.stamp()),
                    _ => Observation::Missing(Missing::Unavailable),
                });
                let current_fact = fact(m, label, current.clone())
                    .id(id)
                    .role(Role::Label)
                    .aria_label(label)
                    .aria_value(current)
                    .test_support();
                v_flex()
                    .id(row_id)
                    .gap_1()
                    .child(current_fact)
                    .children(timeline.map(|timeline| {
                        trace_with_extent(
                            m,
                            timeline,
                            m.trace(Resource::Cpu),
                            TRANSFER_TRACE_HEIGHT,
                            TraceUnit::MegabytesPerSecond,
                            pair_extent,
                        )
                    }))
            },
        ))
}

pub(super) fn horizontal_bar(m: Metrics, value: Observation<f64>, color: Hsla) -> Div {
    div()
        .h_1()
        .w_full()
        .rounded_full()
        .bg(m.track)
        .overflow_hidden()
        .children(scalar(value).map(|v| {
            div()
                .w(relative(v.clamp(0., 100.) as f32 / 100.))
                .h_full()
                .bg(color)
        }))
}

fn request_visible_frame(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    if !cx.reduce_motion()
        && window.is_visible()
        && window.content_mask().bounds.intersects(&bounds)
    {
        window.request_animation_frame();
    }
}

pub(super) fn recovered(value: Div, opacity: f32) -> Div {
    value.when(opacity < 1., |d| {
        d.opacity(opacity).relative().child(
            canvas(request_visible_frame, |_, (), _, _| {})
                .absolute()
                .size_full(),
        )
    })
}

pub(super) fn ring(
    m: Metrics,
    resource: Resource,
    reading: Option<&RingPresentation>,
) -> impl IntoElement {
    let name = tab_name(resource_tab(resource));
    let id = match resource {
        Resource::Cpu => "cpu-ring",
        Resource::Gpu => "gpu-ring",
        Resource::Ram => "ram-ring",
    };
    let text = reading.map_or_else(|| "—".into(), RingPresentation::text);
    let band = reading.map_or(RingBand::Unavailable, RingPresentation::band);
    let motion = m.ring_motion(resource, reading);
    let (label, color) = match (resource, band) {
        (Resource::Ram, RingBand::Unavailable) => {
            (format!("{name} 용량 사용률 {text} · 측정값 없음"), m.border)
        }
        (Resource::Ram, _) => (format!("{name} 용량 사용률 {text}"), m.trace(resource)),
        (_, band) => {
            let status = match band {
                RingBand::Normal => "정상",
                RingBand::Caution => "주의",
                RingBand::High => "높음",
                RingBand::Unavailable => "측정값 없음",
            };
            (format!("{name} {text} · {status}"), m.band(band))
        }
    };
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(label)
        .test_support()
        .relative()
        .size(if m.compact { rems(6.25) } else { RING_DIAMETER })
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            canvas(
                move |bounds, window, cx| {
                    if motion.moving {
                        request_visible_frame(bounds, window, cx);
                    }
                },
                move |bounds, (), window, _| {
                    let center = bounds.center();
                    let radius = bounds.size.width / 2. - RING_STROKE;
                    let paint = |fraction: f32, color, window: &mut Window| {
                        let mut path = PathBuilder::stroke(RING_STROKE);
                        if let PathStyle::Stroke(ref mut style) = path.style {
                            style.line_cap = LineCap::Round;
                            style.line_join = LineJoin::Round;
                        }
                        let steps = (ARC_RESOLUTION * fraction).ceil() as usize;
                        for i in 0..=steps {
                            let clock = TAU * fraction * i as f32 / steps as f32;
                            let p = center + point(radius * clock.sin(), radius * -clock.cos());
                            if i == 0 {
                                path.move_to(p);
                            } else {
                                path.line_to(p);
                            }
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color);
                        }
                    };
                    paint(1., m.border, window);
                    if let Some(fraction) = motion.arc.filter(|&v| v > 0.) {
                        paint(fraction, color, window);
                    }
                },
            )
            .absolute()
            .size_full(),
        )
        .child(
            h_flex()
                .opacity(motion.opacity)
                .items_baseline()
                .gap_0p5()
                .child(
                    div()
                        .text_size(if m.compact { rems(1.875) } else { rems(2.125) })
                        .line_height(relative(1.1))
                        .font_weight(FontWeight::BOLD)
                        .child(text.trim_end_matches('%').to_owned()),
                )
                .when(text.ends_with('%'), |d| {
                    d.child(hint(m, "%").text_sm().font_weight(FontWeight::SEMIBOLD))
                }),
        )
}

#[derive(Clone, Copy)]
pub(super) enum TraceUnit {
    Percent,
    DeviceCpuPercent,
    Watts,
    MegabytesPerSecond,
    MillisecondsPerSecond,
}

pub(super) fn trace(
    m: Metrics,
    timeline: Timeline,
    color: Hsla,
    height: Rems,
    unit: TraceUnit,
) -> impl IntoElement {
    trace_with_extent(m, timeline, color, height, unit, None)
}

fn trace_with_extent(
    m: Metrics,
    timeline: Timeline,
    color: Hsla,
    height: Rems,
    unit: TraceUnit,
    shared_extent: Option<(f32, f32)>,
) -> impl IntoElement {
    if m.hide_trace {
        return Empty.into_any_element();
    }
    let (factor, suffix) = match unit {
        TraceUnit::Percent | TraceUnit::DeviceCpuPercent => (1., "%"),
        TraceUnit::Watts => (1., "W"),
        TraceUnit::MegabytesPerSecond => (1e-6, "MB/s"),
        TraceUnit::MillisecondsPerSecond => (1., "ms/s"),
    };
    let span = timeline.span().as_secs();
    // A subset of cores has a different denominator from whole-device CPU.
    let read_value = match unit {
        TraceUnit::DeviceCpuPercent => TracePlot::measured,
        _ => scalar,
    };
    let points: Vec<_> = timeline
        .points()
        .iter()
        .map(|p| {
            (
                p.x() as f32,
                read_value(p.value()).map(|v| (v * factor) as f32),
                p.connects(),
            )
        })
        .collect();
    let percent = timeline.percent_range().is_some();
    let extent = if let Some(extent) = shared_extent {
        extent
    } else if percent {
        (0., 100.)
    } else {
        let min_span: f32 = if matches!(unit, TraceUnit::MegabytesPerSecond) {
            0.01
        } else {
            1.
        };
        points
            .iter()
            .filter_map(|&(_, v, _)| v)
            .fold((0_f32, min_span), |(lo, hi), v| (lo.min(v), hi.max(v)))
    };
    let observations = points.iter().filter(|p| p.1.is_some()).count();
    let axis = if let Some((_, peak)) = shared_extent {
        let range = transfer_axis_range(peak);
        if observations == 0 {
            format!("{range} · 측정값 없음")
        } else {
            range
        }
    } else if observations == 0 {
        "측정값 없음".into()
    } else if percent {
        "0–100%".into()
    } else {
        let digits = if matches!(unit, TraceUnit::MegabytesPerSecond) {
            2
        } else {
            1
        };
        format!("{:.digits$}–{:.digits$} {suffix}", extent.0, extent.1)
    };
    // A measured, all-idle pair has a zero baseline, but no positive measured range.
    let range = if extent.0 == extent.1 {
        1.
    } else {
        extent.1 - extent.0
    };
    let alternative = if observations == 0 {
        format!("최근 {span}초 · {axis}")
    } else {
        format!("최근 {span}초 · 측정 {observations}회 · {axis}")
    };
    v_flex()
        .gap_1()
        .min_w_0()
        .id("trace")
        .role(Role::Group)
        .aria_label(alternative)
        .test_support()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    TracePlot::new(m, color, bounds).paint(
                        points.into_iter().map(|(x, value, connects)| {
                            (x, value.map(|v| (v - extent.0) / range), connects)
                        }),
                        None,
                        window,
                    );
                },
            )
            .w_full()
            .h(height),
        )
        .child(
            h_flex()
                .justify_between()
                .gap_1()
                .child(hint(m, format!("{span}초 전")))
                .child(hint(m, axis).when(shared_extent.is_some(), |d| d.text_color(m.text)))
                .child(hint(m, "현재")),
        )
        .into_any_element()
}
pub(super) struct TracePlot {
    metrics: Metrics,
    color: Hsla,
    bounds: Bounds<Pixels>,
}

enum TraceMark {
    Dot(Bounds<Pixels>),
    Segment(Point<Pixels>, Point<Pixels>),
}

impl TracePlot {
    pub(super) fn new(metrics: Metrics, color: Hsla, bounds: Bounds<Pixels>) -> Self {
        Self {
            metrics,
            color,
            bounds,
        }
    }

    pub(super) fn fraction(bounds: Bounds<Pixels>, x: Pixels) -> f64 {
        let span = f32::from(bounds.size.width - TRACE_DOT).max(1.);
        f64::from((f32::from(x - bounds.origin.x - TRACE_DOT / 2.) / span).clamp(0., 1.))
    }

    fn position(bounds: Bounds<Pixels>, x: f32, y: f32) -> Point<Pixels> {
        let inset = TRACE_DOT / 2.;
        bounds.origin
            + point(
                inset + (bounds.size.width - TRACE_DOT) * x,
                inset + (bounds.size.height - TRACE_DOT) * (1. - y),
            )
    }

    fn marker_segment(bounds: Bounds<Pixels>, x: f32) -> (Point<Pixels>, Point<Pixels>) {
        (Self::position(bounds, x, 0.), Self::position(bounds, x, 1.))
    }

    pub(super) fn hit_marker(bounds: Bounds<Pixels>, at: Point<Pixels>, x: f32) -> bool {
        let (bottom, top) = Self::marker_segment(bounds, x);
        let half_width = TRACE_STROKE / 2.;
        (top.x - half_width..=top.x + half_width).contains(&at.x)
            && (top.y..=bottom.y).contains(&at.y)
    }

    fn mark(
        bounds: Bounds<Pixels>,
        (x, value, connects): (f32, Option<f32>, bool),
        previous: &mut Option<Point<Pixels>>,
    ) -> Option<TraceMark> {
        let Some(value) = value else {
            *previous = None;
            return None;
        };
        let at = Self::position(bounds, x, value.clamp(0., 1.));
        let inset = TRACE_DOT / 2.;
        Some(match previous.replace(at).filter(|_| connects) {
            Some(last) => TraceMark::Segment(last, at),
            None => TraceMark::Dot(Bounds::new(
                at - point(inset, inset),
                size(TRACE_DOT, TRACE_DOT),
            )),
        })
    }

    pub(super) fn hit_observation<K>(
        bounds: Bounds<Pixels>,
        at: Point<Pixels>,
        points: impl IntoIterator<Item = (K, (f32, Option<f32>, bool))>,
    ) -> Option<K> {
        let mut previous = None;
        points
            .into_iter()
            .filter_map(|(key, value)| {
                let center = match Self::mark(bounds, value, &mut previous)? {
                    TraceMark::Dot(dot) => dot.contains(&at).then(|| dot.center()),
                    // A vertex has no separate hit area; the rest of the line
                    // remains a time cursor, even when points are subpixel-close.
                    TraceMark::Segment(_, end) => (at == end).then_some(end),
                }?;
                let delta = center - at;
                Some((key, f32::from(delta.x).powi(2) + f32::from(delta.y).powi(2)))
            })
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(key, _)| key)
    }

    pub(super) fn paint(
        &self,
        points: impl IntoIterator<Item = (f32, Option<f32>, bool)>,
        cursor: Option<f32>,
        window: &mut Window,
    ) {
        let at = |x, y| Self::position(self.bounds, x, y);
        let mut grid = PathBuilder::stroke(px(1.));
        for h in [0., 0.5, 1.] {
            grid.move_to(at(0., h));
            grid.line_to(at(1., h));
        }
        if let Ok(path) = grid.build() {
            window.paint_path(path, self.metrics.grid);
        }
        let mut path = PathBuilder::stroke(TRACE_STROKE);
        let mut previous = None;
        let mut has_segment = false;
        for value in points {
            match Self::mark(self.bounds, value, &mut previous) {
                Some(TraceMark::Dot(dot)) => window.paint_quad(fill(dot, self.color)),
                Some(TraceMark::Segment(from, to)) => {
                    path.move_to(from);
                    path.line_to(to);
                    has_segment = true;
                }
                None => {}
            }
        }
        if has_segment && let Ok(path) = path.build() {
            window.paint_path(path, self.color);
        }
        if let Some(x) = cursor {
            let mut marker = PathBuilder::stroke(TRACE_STROKE);
            let (bottom, top) = Self::marker_segment(self.bounds, x);
            marker.move_to(bottom);
            marker.line_to(top);
            if let Ok(marker) = marker.build() {
                window.paint_path(marker, self.metrics.focus);
            }
        }
    }
}
