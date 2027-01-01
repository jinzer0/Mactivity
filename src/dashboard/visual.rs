use super::{
    DashboardView, core_motion::fraction, metric_motion::MetricMotion, resource_index,
    resource_tab, tab_name,
};
use crate::dashboard_model::{
    ActivityPresentation, DashboardSample, Resource, RingBand, RingPresentation, Timeline,
    TrendKey, current_value, missing_text,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Colorize, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation, Stamp},
    system::{NativeSample, TransferSample, TransferScope},
};
use std::sync::OnceLock;

mod measurement;
use measurement::transfer_axis_range;
#[cfg(all(test, debug_assertions))]
#[path = "transfer_qa_tests.rs"]
mod transfer_qa_tests;
pub(super) use measurement::{
    measurement_text, memory_capacity, memory_size, memory_size as megabytes, observed, percent,
    resource_percent, transfer_rate,
};

pub(super) const RAIL_WIDTH: Rems = Rems(10.);
pub(super) const COLLECTION_HEIGHT: Rems = Rems(20.);
const TRANSFER_TRACE_HEIGHT: Rems = Rems(3.);
const STACK_WIDTH: f32 = 54.;
const HINT_SIZE: Rems = Rems(0.8125);
const TRACE_STROKE: Pixels = px(1.5);
const TRACE_DOT: Pixels = px(3.);

#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub compact: bool,
    pub dark: bool,
    pub accent: Hsla,
    pub network: Hsla,
    pub storage: Hsla,
    pub power: Hsla,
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
}

impl Metrics {
    pub fn new(window: &Window, cx: &App) -> Self {
        let t = cx.theme();
        let dark = t.is_dark();
        let accent = t.blue;
        let cpu = t.chart_bullish.mix_oklab(t.cyan, 0.65);
        let ram = t.magenta.mix_oklab(t.blue, 0.54);
        let network = t.cyan.mix_oklab(t.blue, 0.77);
        let storage = t.blue.mix_oklab(t.magenta, 0.77);
        let power = t.yellow.mix_oklab(t.chart_bearish, 0.78);
        let canvas = if dark {
            t.background.mix_oklab(t.muted, 0.55)
        } else {
            t.background
        };
        let surface = t.muted.mix_oklab(canvas, if dark { 0.35 } else { 0.64 });
        Self {
            compact: window.viewport_size().height < window.rem_size() * 51.,
            dark,
            accent,
            network: if dark { network } else { network.darken(0.13) },
            storage,
            power: if dark { power } else { power.darken(0.22) },
            super_core: t.blue.mix_oklab(t.magenta, 0.56),
            background: canvas,
            text: t.foreground,
            muted: t.muted_foreground.mix_oklab(t.foreground, 0.75),
            rail: t.sidebar,
            rail_text: t.sidebar_foreground,
            surface,
            border: t.border,
            track: t.muted,
            grid: t.chart_grid.mix_oklab(accent, 0.9),
            focus: accent,
            radius: t.radius,
            normal: t.green.mix_oklab(cpu, 0.58),
            caution: if dark {
                t.yellow
            } else {
                t.yellow.darken(0.28)
            },
            high: t.red,
            consumption_trace: if dark { t.cyan } else { t.cyan.darken(0.25) },
            power_recovery: None,
            traces: [cpu, accent, ram],
            rings: [MetricMotion::default(); 3],
        }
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
        .text_2xl()
        .line_height(relative(1.2))
        .font_weight(FontWeight::BOLD)
        .child(text)
}

pub(super) fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub(super) fn app_mark(owner: &Owner, name: &str, edge: Pixels, m: Metrics) -> AnyElement {
    let fallback = app_placeholder(owner, name, edge, m);
    super::app_icons::app_icon(owner, edge, || fallback)
}

pub(super) fn app_placeholder(owner: &Owner, name: &str, edge: Pixels, m: Metrics) -> AnyElement {
    if matches!(owner, Owner::App(_))
        && let Some(initial) = name.chars().find(|character| character.is_alphanumeric())
    {
        return h_flex()
            .size(edge)
            .flex_shrink_0()
            .justify_center()
            .rounded_md()
            .bg(m.track)
            .text_color(m.muted)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(initial.to_uppercase().to_string())
            .into_any_element();
    }
    Icon::new(match owner {
        Owner::App(_) => IconName::LayoutGrid,
        Owner::System => IconName::Settings2,
        Owner::Unassigned => IconName::Layers,
    })
    .size(edge)
    .flex_shrink_0()
    .text_color(m.muted)
    .into_any_element()
}

pub(super) fn panel(m: Metrics) -> Div {
    v_flex()
        .min_w_0()
        .gap_2()
        .py_2()
        .when(!m.compact, |panel| panel.py_3().gap_3())
}

pub(super) fn panel_title(m: Metrics, icon: IconName, label: impl Into<SharedString>) -> Div {
    h_flex()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(Icon::new(icon).size_4().flex_shrink_0().text_color(m.muted))
        .child(heading(label))
}

pub(super) fn hint(m: Metrics, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(HINT_SIZE)
        .line_height(relative(1.125))
        .text_color(m.muted)
        .child(text.into())
}

pub(super) fn number(text: impl Into<SharedString>) -> Div {
    static FIGURES: OnceLock<FontFeatures> = OnceLock::new();
    let figures = FIGURES.get_or_init(|| FontFeatures(vec![("tnum".into(), 1)].into()));
    div()
        .font_features(figures.clone())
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
    let network = matches!(scope, TransferScope::Interface(_));
    let primary = network && title.is_none();
    let colors = if network {
        [m.network, m.trace(Resource::Gpu)]
    } else {
        [m.storage; 2]
    };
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
    let card = v_flex()
        .id(format!("transfer-{name}"))
        .border_color(m.border)
        .when(primary, |d| d.gap_4())
        .when(network && !primary, |d| d.gap_2().pt_3().border_t_1())
        .when(!network, |d| d.gap_2().py_2().border_b_1())
        .children(title.map(heading));
    let direction = |i: usize| {
        Icon::new(if i == 0 {
            IconName::ArrowDown
        } else {
            IconName::ArrowUp
        })
        .size_4()
        .text_color(colors[i])
    };
    let rate = |i: usize, label: &'static str, id: String| {
        let reading = data.map(|t| if i == 0 { &t.incoming } else { &t.outgoing });
        let current = transfer_rate(match (reading, sample) {
            (Some(reading), Some(s)) => current_value(reading, s.stamp()),
            _ => Observation::Missing(Missing::Unavailable),
        });
        let value = if network {
            let (rate, state) = current
                .split_once(" · ")
                .map_or((current.as_str(), None), |(rate, state)| {
                    (rate, Some(state))
                });
            let rate = number(rate.to_owned())
                .when(primary, |d| d.text_2xl().line_height(relative(1.1)))
                .when(!primary, |d| d.text_base());
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(h_flex().gap_2().child(direction(i)).child(hint(m, label)))
                .child(rate)
                .children(state.map(|state| hint(m, state.to_owned())))
        } else {
            fact(m, label, current.clone())
        };
        value
            .id(id)
            .role(Role::Label)
            .aria_label(label)
            .aria_value(current)
            .test_support()
    };
    let chart = |i: usize, timeline| {
        trace_with_extent(
            m,
            timeline,
            colors[i],
            TRANSFER_TRACE_HEIGHT,
            TraceUnit::MegabytesPerSecond,
            pair_extent,
        )
    };
    if network {
        return card
            .child(
                v_flex()
                    .gap_2()
                    .when(primary, |d| d.child(heading("현재 전송 속도").text_sm()))
                    .child(
                        h_flex().items_stretch().gap_3().children(
                            rows.iter()
                                .enumerate()
                                .map(|(i, (_, label, id))| rate(i, label, id.clone())),
                        ),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .when(primary, |d| {
                        d.pt_3()
                            .border_t_1()
                            .border_color(m.border)
                            .child(heading("최근 전송 기록").text_sm())
                    })
                    .child(h_flex().items_start().gap_3().children(
                        rows.into_iter().zip(timelines).enumerate().filter_map(
                            |(i, ((row_id, label, _), timeline))| {
                                timeline.map(|timeline| {
                                    v_flex()
                                        .id(row_id)
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .when(primary, |d| {
                                            d.child(
                                                h_flex()
                                                    .gap_2()
                                                    .child(direction(i))
                                                    .child(hint(m, label)),
                                            )
                                        })
                                        .child(chart(i, timeline))
                                })
                            },
                        ),
                    )),
            );
    }
    card.children(rows.into_iter().zip(timelines).enumerate().map(
        |(i, ((row_id, label, id), timeline))| {
            v_flex()
                .id(row_id)
                .gap_1()
                .child(rate(i, label, id))
                .children(timeline.map(|timeline| chart(i, timeline)))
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

pub(super) fn resource_meter(
    m: Metrics,
    resource: Resource,
    reading: Option<&RingPresentation>,
    headline: Option<AnyElement>,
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
    let status = match band {
        RingBand::Normal => "정상",
        RingBand::Caution => "주의",
        RingBand::High => "높음",
        RingBand::Unavailable => "측정값 없음",
    };
    let label = match resource {
        Resource::Ram if band == RingBand::Unavailable => {
            format!("{name} 용량 사용률 {text} · {status}")
        }
        Resource::Ram => format!("{name} 용량 사용률 {text}"),
        _ => format!("{name} {text} · {status}"),
    };
    let color = match (resource, band) {
        (_, RingBand::Unavailable) => m.border,
        (Resource::Ram, _) | (_, RingBand::Normal) => m.trace(resource),
        (_, band) => m.band(band),
    };
    let show_status =
        resource != Resource::Ram && matches!(band, RingBand::Caution | RingBand::High);
    let track = div()
        .id(format!("{name}-meter-track"))
        .test_support()
        .relative()
        .h_1()
        .w_full()
        .rounded_full()
        .bg(m.track)
        .when_some(motion.arc, |track, ratio| {
            track.child(
                div()
                    .id(format!("{name}-meter-fill"))
                    .test_support()
                    .h_full()
                    .w(relative(ratio))
                    .rounded_full()
                    .bg(color),
            )
        })
        .when(motion.moving, |track| {
            track.child(
                canvas(request_visible_frame, |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
        });
    let headline = headline.unwrap_or_else(|| {
        h_flex()
            .items_baseline()
            .gap_1()
            .child(
                number(text.trim_end_matches('%').to_owned())
                    .text_size(if m.compact { rems(1.875) } else { rems(2.25) })
                    .line_height(relative(1.))
                    .font_weight(FontWeight::BOLD),
            )
            .when(text.ends_with('%'), |d| {
                d.child(hint(m, "%").text_sm().font_weight(FontWeight::SEMIBOLD))
            })
            .when(show_status, |d| d.child(hint(m, status).text_color(color)))
            .into_any_element()
    });
    recovered(
        v_flex().min_w_0().gap_1().child(headline).child(track),
        motion.opacity,
    )
    .id(id)
    .role(Role::Group)
    .aria_label(label)
    .test_support()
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
    let (factor, suffix) = match unit {
        TraceUnit::Percent | TraceUnit::DeviceCpuPercent => (1., "%"),
        TraceUnit::Watts => (1., "W"),
        TraceUnit::MegabytesPerSecond => (1e-6, "MB/s"),
        TraceUnit::MillisecondsPerSecond => (1., "ms/s"),
    };
    let span = timeline.span().as_secs();
    let latest_is_current = timeline.at(timeline.end()).is_some_and(|current| {
        timeline
            .points()
            .last()
            .is_some_and(|p| p.key() == current.key())
    });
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
                    TracePlot::new(m, color, bounds).paint_series(
                        points.into_iter().map(|(x, value, connects)| {
                            (x, value.map(|v| (v - extent.0) / range), connects)
                        }),
                        None,
                        -extent.0 / range,
                        latest_is_current,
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
                .gap_2()
                .child(hint(m, format!("{span}초 전")).whitespace_nowrap())
                .child(
                    hint(m, axis)
                        .min_w_0()
                        .text_center()
                        .when(observations > 0 || shared_extent.is_some(), |d| {
                            d.text_color(m.text).font_weight(FontWeight::MEDIUM)
                        }),
                )
                .child(hint(m, "현재").whitespace_nowrap()),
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
        self.paint_series(points, cursor, 0., cursor.is_none(), window);
    }

    fn paint_series(
        &self,
        points: impl IntoIterator<Item = (f32, Option<f32>, bool)>,
        cursor: Option<f32>,
        zero: f32,
        emphasize_end: bool,
        window: &mut Window,
    ) {
        let m = self.metrics;
        let field = m.background;
        let at = |x, y| Self::position(self.bounds, x, y);
        let mut grid = PathBuilder::stroke(px(0.75));
        for h in [0.25, 0.5, 0.75] {
            grid.move_to(at(0., h));
            grid.line_to(at(1., h));
            grid.move_to(at(h, 0.));
            grid.line_to(at(h, 1.));
        }
        if let Ok(path) = grid.build() {
            window.paint_path(path, m.grid.opacity(0.68));
        }
        let mut baseline = PathBuilder::stroke(px(1.));
        baseline.move_to(at(0., zero));
        baseline.line_to(at(1., zero));
        if let Ok(path) = baseline.build() {
            window.paint_path(path, m.grid);
        }

        let mut path = PathBuilder::stroke(TRACE_STROKE);
        let mut area = PathBuilder::fill();
        let mut open_span = false;
        let mut previous = None;
        let mut endpoint = None;
        let mut has_segment = false;
        let baseline_y = at(0., 0.).y;
        let mut points = points.into_iter().peekable();
        while let Some(value) = points.next() {
            let last = previous;
            let mark = Self::mark(self.bounds, value, &mut previous);
            if open_span
                && !matches!(mark, Some(TraceMark::Segment(..)))
                && let Some(end) = last
            {
                area.line_to(point(end.x, baseline_y));
                area.close();
                open_span = false;
            }
            let latest = emphasize_end && points.peek().is_none();
            match mark {
                Some(TraceMark::Dot(dot)) if latest => endpoint = Some(dot.center()),
                Some(TraceMark::Dot(dot)) => {
                    window.paint_quad(fill(dot, self.color).corner_radii(TRACE_DOT / 2.))
                }
                Some(TraceMark::Segment(from, to)) => {
                    // On signed charts the zero line carries the meaning. Both
                    // fill and stroke only use producer-approved connected edges.
                    if zero == 0. {
                        if !open_span {
                            area.move_to(point(from.x, baseline_y));
                            area.line_to(from);
                            open_span = true;
                        }
                        area.line_to(to);
                    }
                    path.move_to(from);
                    path.line_to(to);
                    has_segment = true;
                    if latest {
                        endpoint = Some(to);
                    }
                }
                None => {}
            }
        }
        if open_span && let Some(end) = previous {
            area.line_to(point(end.x, baseline_y));
            area.close();
        }
        if zero == 0.
            && has_segment
            && let Ok(path) = area.build()
        {
            window.paint_path(path, self.color.opacity(if m.dark { 0.12 } else { 0.08 }));
        }
        if has_segment && let Ok(path) = path.build() {
            window.paint_path(path, self.color);
        }
        if let Some(end) = endpoint {
            self.paint_endpoint(end, field, window);
        }
        if let Some(x) = cursor {
            let mut marker = PathBuilder::stroke(TRACE_STROKE);
            let (bottom, top) = Self::marker_segment(self.bounds, x);
            marker.move_to(bottom);
            marker.line_to(top);
            if let Ok(marker) = marker.build() {
                window.paint_path(marker, m.focus);
            }
            let cap = Bounds::centered_at(top + point(px(0.), px(1.)), size(px(3.), px(3.)));
            window.paint_quad(fill(cap, m.focus).corner_radii(px(1.5)));
        }
    }

    fn paint_endpoint(&self, end: Point<Pixels>, field: Hsla, window: &mut Window) {
        let diameter = px(5.);
        window.paint_quad(
            fill(
                Bounds::centered_at(end, size(diameter, diameter)),
                self.color,
            )
            .corner_radii(diameter / 2.)
            .border_widths(px(0.75))
            .border_color(field),
        );
    }
}
